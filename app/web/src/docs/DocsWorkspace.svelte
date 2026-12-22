<script lang="ts">
  import { onDestroy, onMount, type Component } from "svelte";
  import { apiRequest, getCsrfToken, type ApiError } from "../api/client";
  import { DraftController } from "../drafts/draftStore";
  import { formatFeatureMessage, loadFeatureCatalog } from "../i18n/feature";
  import type { Locale, MessageCatalog, MessageParams } from "../i18n/index";
  import type { DocBlockDTO } from "./ProseMirrorEditor.svelte";
  import DocTableRefsPanel from "./DocTableRefsPanel.svelte";
  import {
    formatDocAiError,
    normalizeFreshnessResponse,
    type DocSourceFreshness,
  } from "../ai/docAiHelpers";

  type Translator = (id: string, params?: MessageParams) => string;

  interface DocSummary {
    doc_uid: string;
    project_uid: string;
    title: string;
    folder_uid?: string | null;
    sort_order?: number;
    is_pinned: boolean;
    is_template?: boolean;
    current_version: number;
    plain_text_excerpt: string;
    updated_at_ms: number;
  }

  interface DocLeaseView {
    holder_uid: string;
    holder_kind: string;
    expires_at_ms: number;
  }

  interface DocDetail {
    doc_uid: string;
    project_uid: string;
    title: string;
    is_pinned: boolean;
    current_version: number;
    plain_text: string;
    blocks: DocBlockDTO[];
    active_lease: DocLeaseView | null;
  }

  interface DocVersionEntry {
    version_no: number;
    save_kind: string;
    snapshot_name: string | null;
    has_compressed_snapshot: boolean;
    uncompressed_bytes: number | null;
    compressed_bytes: number | null;
    author_uid: string;
    created_at_ms: number;
  }

  interface DocDiffItem {
    block_uid: string;
    change: string;
    before_text: string | null;
    after_text: string | null;
  }

  interface DocDiff {
    from_version: number;
    to_version: number;
    title_changed: boolean;
    from_title: string;
    to_title: string;
    items: DocDiffItem[];
  }

  let {
    t,
    locale,
    projectUid,
    userUid,
    canWrite,
    isProjectAdmin,
    onNavigate,
  }: {
    t: Translator;
    locale: Locale;
    projectUid: string;
    userUid: string;
    canWrite: boolean;
    isProjectAdmin: boolean;
    onNavigate?: (path: string) => void;
  } = $props();

  let convertingDocToTasks = $state(false);
  let docAiToolsOpen = $state(false);
  let docAiGenerateOpen = $state(false);
  let AiDocToolsComp = $state<Component<any> | null>(null);
  let docFreshness = $state<DocSourceFreshness | null>(null);
  let refreshingReport = $state(false);

  async function ensureAiDocToolsLoaded(): Promise<void> {
    if (!AiDocToolsComp) {
      const m = await import("../ai/AiDocToolsPanel.svelte");
      AiDocToolsComp = m.default;
    }
  }

  function toggleDocAiTools(): void {
    docAiToolsOpen = !docAiToolsOpen;
    if (docAiToolsOpen) void ensureAiDocToolsLoaded();
  }

  function toggleDocAiGenerate(): void {
    docAiGenerateOpen = !docAiGenerateOpen;
    if (docAiGenerateOpen) void ensureAiDocToolsLoaded();
  }

  async function loadDocFreshness(docUid: string): Promise<void> {
    try {
      const raw = await apiRequest<unknown>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/docs/${encodeURIComponent(docUid)}/source-freshness`,
      );
      docFreshness = normalizeFreshnessResponse(raw);
    } catch {
      docFreshness = null;
    }
  }

  async function openPlanFromDoc(planUid: string): Promise<void> {
    await releaseCurrentLease();
    if (onNavigate) {
      onNavigate(`/projects/${encodeURIComponent(projectUid)}?plan=${encodeURIComponent(planUid)}`);
    }
  }

  async function handleRefreshReportPreview(): Promise<void> {
    if (!activeDoc || refreshingReport) return;
    refreshingReport = true;
    errorMsg = null;
    try {
      const res = await apiRequest<{ plan: { plan_uid: string } }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/docs/${encodeURIComponent(activeDoc.doc_uid)}/refresh-report/preview`,
        { method: "POST", csrf: true, body: {} },
      );
      if (res.plan?.plan_uid) {
        await openPlanFromDoc(res.plan.plan_uid);
      }
    } catch (e) {
      errorMsg = formatDocAiError(t, e);
    } finally {
      refreshingReport = false;
    }
  }

  async function handleDocToTasks(): Promise<void> {
    if (!activeDoc || convertingDocToTasks) return;
    convertingDocToTasks = true;
    errorMsg = null;
    try {
      const res = await apiRequest<{ plan: { plan_uid: string } }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/docs/${encodeURIComponent(activeDoc.doc_uid)}/to-tasks/preview`,
        {
          method: "POST",
          csrf: true,
          body: {},
        },
      );
      if (res.plan?.plan_uid && onNavigate) {
        onNavigate(`/projects/${encodeURIComponent(projectUid)}?plan=${encodeURIComponent(res.plan.plan_uid)}`);
      }
    } catch (e) {
      errorMsg = e instanceof Error ? e.message : t("ai.planning.error.no_tasks");
    } finally {
      convertingDocToTasks = false;
    }
  }

  let docsCatalog = $state<MessageCatalog>({});
  const tf = $derived((id: string, params?: MessageParams) =>
    formatFeatureMessage(locale, docsCatalog, t, id, params),
  );

  let docs = $state<DocSummary[]>([]);
  let folders = $state<Array<{ folder_uid: string; name: string }>>([]);
  let newFolderName = $state("");
  let favoriteUids = $state<string[]>([]);
  let loadingList = $state(true);
  let newTitle = $state("");
  let activeDoc = $state<DocDetail | null>(null);
  let docLinks = $state<
    Array<{
      link_uid: string;
      target_type: string;
      target_uid: string;
      ref_mode: string;
      live_status: string;
      live_title: string | null;
      snapshot_title: string;
      source_updated: boolean;
    }>
  >([]);
  let docBacklinks = $state<Array<{ link_uid: string; source_doc_uid: string; source_doc_title: string }>>([]);
  let docComments = $state<
    Array<{
      comment_uid: string;
      block_uid: string;
      anchor_stale: boolean;
      quote_excerpt: string;
      body: string;
      status: string;
    }>
  >([]);
  let newLinkTarget = $state("");
  let newCommentBody = $state("");
  let importMdText = $state("");
  let importPreview = $state<{
    suggested_title: string;
    blocks: unknown[];
    issues: Array<{ location: string; kind: string; detail: string }>;
  } | null>(null);
  let exportedMdResult = $state<string | null>(null);
  let exportBlockedMsgId = $state<string | null>(null);
  let paginatedPreview = $state<{
    page_count: number;
    pages: Array<{ page_no: number; lines: Array<{ text: string; kind: string }> }>;
  } | null>(null);
  let editTitle = $state("");
  let editBlocks = $state<DocBlockDTO[]>([]);
  let leaseToken = $state<string | null>(null);
  let lockedByOther = $state<string | null>(null);
  let leaseTakenOver = $state(false);
  let takeoverReason = $state("");
  let saveState = $state<"idle" | "dirty" | "saving" | "autosaved" | "failed">("idle");
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);
  let fullscreen = $state(false);
  let scrollBeforeFullscreen = 0;

  let snapshotName = $state("");
  let versionsOpen = $state(false);
  let versions = $state<DocVersionEntry[]>([]);
  let activeDiff = $state<DocDiff | null>(null);
  let localDraftFound = $state<string | null>(null);

  let EditorComp = $state<Component<any> | null>(null);
  let autoSaveTimer: ReturnType<typeof setTimeout> | null = null;
  let renewTimer: ReturnType<typeof setInterval> | null = null;

  const canEditActive = $derived(Boolean(activeDoc && canWrite && leaseToken && !leaseTakenOver));

  $effect(() => {
    const loc = locale;
    void loadFeatureCatalog("docs", loc)
      .then((cat) => {
        docsCatalog = cat;
      })
      .catch(() => {});
  });

  function draftCtrlFor(docUid: string): DraftController {
    return new DraftController(window.localStorage, userUid, `doc:${docUid}`, false);
  }

  function clearTimers(): void {
    if (autoSaveTimer) {
      clearTimeout(autoSaveTimer);
      autoSaveTimer = null;
    }
    if (renewTimer) {
      clearInterval(renewTimer);
      renewTimer = null;
    }
  }

  async function releaseCurrentLease(): Promise<void> {
    clearTimers();
    if (activeDoc && leaseToken) {
      const duid = activeDoc.doc_uid;
      const tok = leaseToken;
      leaseToken = null;
      try {
        await apiRequest(`/api/v1/docs/${encodeURIComponent(duid)}/lease/release`, {
          method: "POST",
          csrf: true,
          body: { lease_token: tok },
        });
      } catch {
        // Ignore best-effort release errors on close.
      }
    }
  }

  async function loadList(): Promise<void> {
    loadingList = true;
    errorMsg = null;
    try {
      const [res, fRes, favRes] = await Promise.all([
        apiRequest<{ documents: DocSummary[] }>(`/api/v1/projects/${encodeURIComponent(projectUid)}/docs`),
        apiRequest<{ folders: Array<{ folder_uid: string; name: string }> }>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/doc-folders`,
        ),
        apiRequest<{ doc_uids: string[] }>("/api/v1/docs/favorites"),
      ]);
      docs = res.documents;
      folders = fRes.folders;
      favoriteUids = favRes.doc_uids;
    } catch (e) {
      errorMsg = e && typeof e === "object" && "message_id" in e ? tf((e as ApiError).message_id) : tf("system.error.internal");
    } finally {
      loadingList = false;
    }
  }

  async function createFolder(): Promise<void> {
    const name = newFolderName.trim();
    if (!name || !canWrite) return;
    await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/doc-folders`, {
      method: "POST",
      csrf: true,
      body: { name },
    });
    newFolderName = "";
    await loadList();
  }

  async function loadDocExtras(docUid: string): Promise<void> {
    try {
      const [lRes, bRes, cRes] = await Promise.all([
        apiRequest<{ links: typeof docLinks }>(`/api/v1/docs/${encodeURIComponent(docUid)}/links`),
        apiRequest<{ backlinks: typeof docBacklinks }>(
          `/api/v1/docs/backlinks?target_type=document&target_uid=${encodeURIComponent(docUid)}`,
        ),
        apiRequest<{ comments: typeof docComments }>(`/api/v1/docs/${encodeURIComponent(docUid)}/comments`),
      ]);
      docLinks = lRes.links;
      docBacklinks = bRes.backlinks;
      docComments = cRes.comments;
    } catch {
      // Ignore secondary panel errors.
    }
    void loadDocFreshness(docUid);
  }

  async function togglePin(): Promise<void> {
    if (!activeDoc || !canWrite) return;
    const next = !activeDoc.is_pinned;
    await apiRequest(`/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/meta`, {
      method: "POST",
      csrf: true,
      body: { is_pinned: next },
    });
    activeDoc = { ...activeDoc, is_pinned: next };
  }

  async function toggleFavorite(): Promise<void> {
    if (!activeDoc) return;
    const isFav = favoriteUids.includes(activeDoc.doc_uid);
    await apiRequest(`/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/favorite`, {
      method: "POST",
      csrf: true,
      body: { favorited: !isFav },
    });
    favoriteUids = !isFav
      ? [...favoriteUids, activeDoc.doc_uid]
      : favoriteUids.filter((u) => u !== activeDoc!.doc_uid);
  }

  async function duplicateActiveDoc(): Promise<void> {
    if (!activeDoc || !canWrite) return;
    const res = await apiRequest<{ document: DocDetail }>(
      `/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/copy`,
      { method: "POST", csrf: true, body: {} },
    );
    await loadList();
    await openDoc(res.document.doc_uid);
  }

  async function markAsTemplate(): Promise<void> {
    if (!activeDoc || !canWrite) return;
    await apiRequest(`/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/meta`, {
      method: "POST",
      csrf: true,
      body: { is_template: true },
    });
    infoMsg = tf("docs.template_btn");
  }

  async function addReferenceLink(): Promise<void> {
    if (!activeDoc || !canWrite) return;
    const target = newLinkTarget.trim();
    if (!target) return;
    const targetType = target.startsWith("tsk-") ? "task" : "document";
    await apiRequest(`/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/links`, {
      method: "POST",
      csrf: true,
      body: {
        source_block_uid: editBlocks[0]?.block_uid ?? null,
        target_type: targetType,
        target_uid: target,
        ref_mode: "snapshot",
      },
    });
    newLinkTarget = "";
    await loadDocExtras(activeDoc.doc_uid);
  }

  async function addParagraphComment(): Promise<void> {
    if (!activeDoc || !canWrite) return;
    const body = newCommentBody.trim();
    if (!body) return;
    const blkUid = editBlocks[0]?.block_uid ?? "blk-root";
    await apiRequest(`/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/comments`, {
      method: "POST",
      csrf: true,
      body: { block_uid: blkUid, body },
    });
    newCommentBody = "";
    await loadDocExtras(activeDoc.doc_uid);
  }

  async function previewMdImport(): Promise<void> {
    if (!importMdText.trim() || !canWrite) return;
    const res = await apiRequest<{ preview: NonNullable<typeof importPreview> }>(
      `/api/v1/projects/${encodeURIComponent(projectUid)}/docs/import/preview`,
      {
        method: "POST",
        csrf: true,
        body: { format: "markdown", file_name: "import.md", content: importMdText },
      },
    );
    importPreview = res.preview;
  }

  async function commitMdImport(): Promise<void> {
    if (!importMdText.trim() || !canWrite) return;
    const res = await apiRequest<{ document: DocDetail }>(
      `/api/v1/projects/${encodeURIComponent(projectUid)}/docs/import/commit`,
      {
        method: "POST",
        csrf: true,
        body: { format: "markdown", file_name: "import.md", content: importMdText },
      },
    );
    importMdText = "";
    importPreview = null;
    await loadList();
    await openDoc(res.document.doc_uid);
  }

  function clearExportBlockedBanner(): void {
    exportBlockedMsgId = null;
  }

  async function exportCurrentMarkdown(): Promise<void> {
    if (!activeDoc) return;
    errorMsg = null;
    exportBlockedMsgId = null;
    try {
      const res = await apiRequest<{ export: { markdown: string } }>(
        `/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/export/markdown`,
      );
      exportedMdResult = res.export.markdown;
    } catch (e: unknown) {
      exportedMdResult = null;
      if (e && typeof e === "object") {
        const err = e as Partial<ApiError>;
        if (
          err.status === 403 &&
          (err.code === "EXPORT_REF_UNAUTHORIZED" || err.message_id === "docs.table_ref.export_blocked")
        ) {
          exportBlockedMsgId = "docs.table_ref.export_blocked";
          return;
        }
        if (typeof err.message_id === "string" && err.message_id) {
          errorMsg = tf(err.message_id);
          return;
        }
      }
      errorMsg = tf("docs.table_ref.export_failed");
    }
  }

  async function handleBinaryExportClick(event: MouseEvent, format: "docx" | "pdf"): Promise<void> {
    if (!activeDoc) return;
    event.preventDefault();
    errorMsg = null;
    exportBlockedMsgId = null;
    const url = `/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/export/${format}`;
    try {
      const resp = await fetch(url, { credentials: "same-origin" });
      if (!resp.ok) {
        let errData: Record<string, unknown> = {};
        try {
          const parsed = await resp.json();
          if (parsed && typeof parsed === "object") {
            errData = parsed as Record<string, unknown>;
          }
        } catch {
          // Ignore non-JSON error body.
        }
        if (
          resp.status === 403 &&
          (errData.code === "EXPORT_REF_UNAUTHORIZED" || errData.message_id === "docs.table_ref.export_blocked")
        ) {
          exportedMdResult = null;
          exportBlockedMsgId = "docs.table_ref.export_blocked";
          return;
        }
        const msgId = typeof errData.message_id === "string" ? errData.message_id : "docs.table_ref.export_failed";
        errorMsg = tf(msgId);
        return;
      }
      const blob = await resp.blob();
      const objUrl = URL.createObjectURL(blob);
      const anchor = document.createElement("a");
      anchor.href = objUrl;
      anchor.download = `${activeDoc.title || activeDoc.doc_uid}.${format}`;
      document.body.appendChild(anchor);
      anchor.click();
      anchor.remove();
      setTimeout(() => URL.revokeObjectURL(objUrl), 5000);
    } catch {
      errorMsg = tf("docs.table_ref.export_failed");
    }
  }

  function handleDocxExportClick(event: MouseEvent): void {
    void handleBinaryExportClick(event, "docx");
  }

  function handlePdfExportClick(event: MouseEvent): void {
    void handleBinaryExportClick(event, "pdf");
  }

  async function loadPaginatedPreview(): Promise<void> {
    if (!activeDoc) return;
    const res = await apiRequest<{ layout: NonNullable<typeof paginatedPreview> }>(
      `/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/preview-pages`,
    );
    paginatedPreview = res.layout;
  }

  async function toggleCommentResolved(commentUid: string, currentlyResolved: boolean): Promise<void> {
    if (!activeDoc || !canWrite) return;
    await apiRequest(`/api/v1/doc-comments/${encodeURIComponent(commentUid)}/status`, {
      method: "POST",
      csrf: true,
      body: { resolved: !currentlyResolved },
    });
    await loadDocExtras(activeDoc.doc_uid);
  }

  async function createDoc(): Promise<void> {
    const title = newTitle.trim();
    if (!title || !canWrite) return;
    errorMsg = null;
    try {
      const res = await apiRequest<{ document: DocDetail }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/docs`,
        {
          method: "POST",
          csrf: true,
          body: {
            title,
            blocks: [
              {
                block_type: "paragraph",
                attrs: {},
                content: [{ type: "text", text: title }],
              },
            ],
          },
        },
      );
      newTitle = "";
      await loadList();
      await openDoc(res.document.doc_uid);
    } catch (e) {
      errorMsg = e && typeof e === "object" && "message_id" in e ? tf((e as ApiError).message_id) : tf("system.error.internal");
    }
  }

  async function ensureEditorLoaded(): Promise<void> {
    if (!EditorComp) {
      const mod = await import("./ProseMirrorEditor.svelte");
      EditorComp = mod.default;
    }
  }

  async function openDoc(docUid: string): Promise<void> {
    await releaseCurrentLease();
    errorMsg = null;
    infoMsg = null;
    exportBlockedMsgId = null;
    exportedMdResult = null;
    paginatedPreview = null;
    lockedByOther = null;
    leaseTakenOver = false;
    versionsOpen = false;
    activeDiff = null;
    localDraftFound = null;

    await ensureEditorLoaded();
    try {
      const res = await apiRequest<{ document: DocDetail }>(`/api/v1/docs/${encodeURIComponent(docUid)}`);
      activeDoc = res.document;
      editTitle = res.document.title;
      editBlocks = res.document.blocks;
      saveState = "idle";

      const existingDraft = draftCtrlFor(docUid).loadLocal();
      if (existingDraft) {
        localDraftFound = existingDraft.content;
      }

      if (canWrite) {
        await tryAcquireLease(docUid);
      }
      await loadDocExtras(docUid);
    } catch (e) {
      errorMsg = e && typeof e === "object" && "message_id" in e ? tf((e as ApiError).message_id) : tf("system.error.internal");
    }
  }

  async function tryAcquireLease(docUid: string): Promise<void> {
    try {
      const lres = await apiRequest<{ lease: { lease_token: string } }>(
        `/api/v1/docs/${encodeURIComponent(docUid)}/lease/acquire`,
        { method: "POST", csrf: true, body: {} },
      );
      leaseToken = lres.lease.lease_token;
      lockedByOther = null;
      leaseTakenOver = false;
      startRenewLoop(docUid);
    } catch (e: any) {
      if (e && e.status === 423) {
        leaseToken = null;
        lockedByOther = e.detail || "another member";
      }
    }
  }

  function startRenewLoop(docUid: string): void {
    clearTimers();
    renewTimer = setInterval(() => {
      if (!leaseToken) return;
      void apiRequest(`/api/v1/docs/${encodeURIComponent(docUid)}/lease/renew`, {
        method: "POST",
        csrf: true,
        body: { lease_token: leaseToken },
      }).catch((err: any) => {
        if (err && err.status === 423) {
          leaseTakenOver = true;
          leaseToken = null;
          clearTimers();
        }
      });
    }, 60_000);
  }

  async function adminTakeover(): Promise<void> {
    if (!activeDoc || !isProjectAdmin) return;
    const reason = takeoverReason.trim();
    if (!reason) {
      errorMsg = tf("docs.lease_takeover_reason");
      return;
    }
    errorMsg = null;
    try {
      const res = await apiRequest<{ lease: { lease_token: string } }>(
        `/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/lease/takeover`,
        { method: "POST", csrf: true, body: { reason } },
      );
      leaseToken = res.lease.lease_token;
      lockedByOther = null;
      leaseTakenOver = false;
      takeoverReason = "";
      startRenewLoop(activeDoc.doc_uid);
    } catch (e) {
      errorMsg = e && typeof e === "object" && "message_id" in e ? tf((e as ApiError).message_id) : tf("system.error.internal");
    }
  }

  function handleBlocksChanged(nextBlocks: DocBlockDTO[]): void {
    editBlocks = nextBlocks;
    saveState = "dirty";
    if (!activeDoc || !canEditActive) return;
    if (autoSaveTimer) clearTimeout(autoSaveTimer);
    autoSaveTimer = setTimeout(() => {
      void persistSave("auto");
    }, 2500);
  }

  async function persistSave(kind: "manual" | "auto" | "named"): Promise<void> {
    if (!activeDoc || !leaseToken) return;
    if (autoSaveTimer) {
      clearTimeout(autoSaveTimer);
      autoSaveTimer = null;
    }
    saveState = "saving";
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{
        receipt: {
          version_no: number;
          blocks: DocBlockDTO[];
          plain_text: string;
        };
      }>(`/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/save`, {
        method: "POST",
        csrf: true,
        body: {
          lease_token: leaseToken,
          expected_version: activeDoc.current_version,
          title: editTitle,
          blocks: editBlocks,
          save_kind: kind,
          snapshot_name: kind === "named" ? snapshotName.trim() : null,
        },
      });
      activeDoc = {
        ...activeDoc,
        title: editTitle,
        current_version: res.receipt.version_no,
        blocks: res.receipt.blocks,
        plain_text: res.receipt.plain_text,
      };
      editBlocks = res.receipt.blocks;
      saveState = kind === "auto" ? "autosaved" : "idle";
      if (kind === "named") {
        snapshotName = "";
        await loadVersions();
      }
      draftCtrlFor(activeDoc.doc_uid).clearLocal();
      localDraftFound = null;
    } catch (e: any) {
      saveState = "failed";
      if (e && (e.status === 423 || e.code === "LEASE_INVALID_OR_EXPIRED")) {
        leaseTakenOver = true;
        leaseToken = null;
        clearTimers();
        errorMsg = tf("docs.lease_taken_over");
      } else {
        errorMsg = e && typeof e === "object" && "message_id" in e ? tf((e as ApiError).message_id) : tf("docs.save_status_failed");
      }
    }
  }

  function saveAsLocalDraft(): void {
    if (!activeDoc) return;
    const payload = JSON.stringify({ title: editTitle, blocks: editBlocks });
    draftCtrlFor(activeDoc.doc_uid).saveLocal(payload, Date.now(), activeDoc.current_version);
    infoMsg = tf("docs.draft_saved");
  }

  function restoreLocalDraft(): void {
    if (!activeDoc || !localDraftFound) return;
    try {
      const parsed = JSON.parse(localDraftFound) as { title?: string; blocks?: DocBlockDTO[] };
      if (parsed.title) editTitle = parsed.title;
      if (Array.isArray(parsed.blocks)) editBlocks = parsed.blocks;
      saveState = "dirty";
      localDraftFound = null;
    } catch {
      localDraftFound = null;
    }
  }

  function discardLocalDraft(): void {
    if (!activeDoc) return;
    draftCtrlFor(activeDoc.doc_uid).clearLocal();
    localDraftFound = null;
  }

  async function loadVersions(): Promise<void> {
    if (!activeDoc) return;
    const res = await apiRequest<{ versions: DocVersionEntry[] }>(
      `/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/versions`,
    );
    versions = res.versions;
  }

  async function toggleVersions(): Promise<void> {
    versionsOpen = !versionsOpen;
    if (versionsOpen) {
      await loadVersions();
    }
  }

  async function showDiff(fromVer: number): Promise<void> {
    if (!activeDoc) return;
    const res = await apiRequest<{ diff: DocDiff }>(
      `/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/diff?from=${fromVer}&to=${activeDoc.current_version}`,
    );
    activeDiff = res.diff;
  }

  async function restoreVersion(targetVer: number): Promise<void> {
    if (!activeDoc || !leaseToken) return;
    try {
      const res = await apiRequest<{ receipt: { version_no: number; title?: string; blocks: DocBlockDTO[]; plain_text: string } }>(
        `/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/restore`,
        {
          method: "POST",
          csrf: true,
          body: {
            lease_token: leaseToken,
            expected_version: activeDoc.current_version,
            target_version: targetVer,
          },
        },
      );
      const nextTitle = res.receipt.title || activeDoc.title;
      activeDoc = {
        ...activeDoc,
        title: nextTitle,
        current_version: res.receipt.version_no,
        blocks: res.receipt.blocks,
        plain_text: res.receipt.plain_text,
      };
      if (res.receipt.title) {
        editTitle = res.receipt.title;
      }
      editBlocks = res.receipt.blocks;
      saveState = "idle";
      await loadVersions();
    } catch (e: any) {
      errorMsg = e?.detail || tf("docs.save_status_failed");
    }
  }

  function toggleFullscreen(): void {
    if (!fullscreen) {
      scrollBeforeFullscreen = window.scrollY;
      fullscreen = true;
    } else {
      fullscreen = false;
      requestAnimationFrame(() => window.scrollTo(0, scrollBeforeFullscreen));
    }
  }

  async function backToList(): Promise<void> {
    fullscreen = false;
    exportBlockedMsgId = null;
    exportedMdResult = null;
    paginatedPreview = null;
    await releaseCurrentLease();
    activeDoc = null;
    docFreshness = null;
    docAiToolsOpen = false;
    await loadList();
  }

  function handlePageHide(): void {
    if (activeDoc && leaseToken) {
      const duid = activeDoc.doc_uid;
      const tok = leaseToken;
      leaseToken = null;
      try {
        const headers: Record<string, string> = { "content-type": "application/json" };
        const csrf = getCsrfToken();
        if (csrf) {
          headers["x-csrf-token"] = csrf;
        }
        void fetch(`/api/v1/docs/${encodeURIComponent(duid)}/lease/release`, {
          method: "POST",
          keepalive: true,
          credentials: "same-origin",
          headers,
          body: JSON.stringify({ lease_token: tok }),
        });
      } catch {
        // Ignore on unload.
      }
    }
  }

  onMount(() => {
    window.addEventListener("pagehide", handlePageHide);
    void loadList();
  });

  onDestroy(() => {
    window.removeEventListener("pagehide", handlePageHide);
    void releaseCurrentLease();
  });
</script>

<section class="docs-root" class:docs-fullscreen={fullscreen} data-testid="docs-workspace">
  {#if !activeDoc}
    <div class="nk-card">
      <h2 style="margin-top: 0;">{tf("docs.title")}</h2>
      {#if canWrite}
        <div class="nk-row" style="margin-bottom: 12px;">
          <input
            class="nk-input"
            type="text"
            aria-label={tf("docs.new_title_placeholder")}
            placeholder={tf("docs.new_title_placeholder")}
            bind:value={newTitle}
            data-testid="doc-new-title-input"
          />
          <button type="button" class="nk-button nk-button-primary" onclick={() => void createDoc()} data-testid="doc-create-btn">
            {tf("docs.create_btn")}
          </button>
          <input
            class="nk-input"
            type="text"
            aria-label={tf("docs.folder_placeholder")}
            placeholder={tf("docs.folder_placeholder")}
            bind:value={newFolderName}
            data-testid="doc-folder-input"
          />
          <button type="button" class="nk-button" onclick={() => void createFolder()} data-testid="doc-folder-create-btn">
            {tf("docs.folder_create")}
          </button>
          <button
            type="button"
            class="nk-button"
            aria-expanded={docAiGenerateOpen}
            onclick={toggleDocAiGenerate}
            data-testid="doc-ai-generate-open-btn"
          >
            {t("ai.doc.generate_open_btn")}
          </button>
        </div>
      {/if}

      {#if docAiGenerateOpen && AiDocToolsComp}
        <AiDocToolsComp
          {t}
          {projectUid}
          mode="generate"
          onOpenPlan={(planUid: string) => void openPlanFromDoc(planUid)}
          onClose={() => (docAiGenerateOpen = false)}
        />
      {/if}

      {#if folders.length > 0}
        <ul class="docs-folders" data-testid="doc-folders-list">
          {#each folders as f (f.folder_uid)}
            <li>{f.name}</li>
          {/each}
        </ul>
      {/if}

      {#if canWrite}
        <div class="docs-import-box" data-testid="doc-import-box">
          <textarea
            class="nk-input"
            rows="3"
            aria-label={tf("docs.import_md_placeholder")}
            placeholder={tf("docs.import_md_placeholder")}
            bind:value={importMdText}
            data-testid="doc-import-md-input"
          ></textarea>
          <div class="nk-row" style="margin-top: 6px;">
            <button type="button" class="nk-button" onclick={() => void previewMdImport()} data-testid="doc-import-preview-btn">
              {tf("docs.import_preview_btn")}
            </button>
            {#if importPreview}
              <button type="button" class="nk-button nk-button-primary" onclick={() => void commitMdImport()} data-testid="doc-import-commit-btn">
                {tf("docs.import_commit_btn")}
              </button>
            {/if}
          </div>
          {#if importPreview}
            <div data-testid="doc-import-preview-panel">
              <strong>{tf("docs.import_issues_title")} ({importPreview.issues.length})</strong>
              <ul>
                {#each importPreview.issues as iss (iss.location + iss.detail)}
                  <li>{iss.location} [{iss.kind}]: {iss.detail}</li>
                {/each}
              </ul>
            </div>
          {/if}
        </div>
      {/if}

      {#if errorMsg}
        <div class="nk-alert-error" role="alert">{errorMsg}</div>
      {/if}

      {#if loadingList}
        <p class="nk-muted">{tf("docs.loading_editor")}</p>
      {:else if docs.length === 0}
        <p class="nk-muted" data-testid="docs-empty">{tf("docs.empty")}</p>
      {:else}
        <ul class="docs-list" data-testid="docs-list">
          {#each docs as item (item.doc_uid)}
            <li class="docs-list-item">
              <button
                type="button"
                class="docs-open-btn"
                onclick={() => void openDoc(item.doc_uid)}
                data-testid={`open-doc-${item.doc_uid}`}
              >
                <strong>{item.title}</strong>
                <span class="nk-muted">v{item.current_version}</span>
              </button>
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  {:else}
    <div class="nk-card docs-editor-card">
      <div class="nk-row" style="justify-content: space-between; margin-bottom: 8px; flex-wrap: wrap;">
        <div class="nk-row">
          <button type="button" class="nk-button" onclick={() => void backToList()} data-testid="doc-back-btn">
            {tf("docs.back_list")}
          </button>
          <input
            class="nk-input"
            type="text"
            aria-label={tf("docs.new_title_placeholder")}
            disabled={!canEditActive}
            bind:value={editTitle}
            oninput={() => { saveState = "dirty"; }}
            data-testid="doc-title-input"
          />
          <span class="nk-muted" data-testid="doc-version-badge">
            {tf("docs.version_label", { version: activeDoc.current_version })}
          </span>
        </div>

        <div class="nk-row">
          <span class="nk-muted" data-testid="doc-save-status">
            {tf(`docs.save_status_${saveState}`)}
          </span>
          {#if canEditActive}
            <button
              type="button"
              class="nk-button nk-button-primary"
              onclick={() => void persistSave("manual")}
              data-testid="doc-save-btn"
            >
              {tf("docs.save_manual")}
            </button>
          {/if}
          <button
            type="button"
            class="nk-button"
            aria-expanded={docAiToolsOpen}
            onclick={toggleDocAiTools}
            data-testid="doc-ai-tools-btn"
          >
            {t("ai.doc.tools_open_btn")}
          </button>
          <button
            type="button"
            class="nk-button"
            disabled={convertingDocToTasks}
            onclick={() => void handleDocToTasks()}
            data-testid="doc-to-tasks-btn"
          >
            {convertingDocToTasks
              ? t("ai.planning.doc_to_tasks_busy")
              : t("ai.planning.doc_to_tasks_btn")}
          </button>
          <button type="button" class="nk-button" onclick={() => void toggleVersions()} data-testid="doc-versions-btn">
            {tf("docs.versions_toggle")}
          </button>
          <button type="button" class="nk-button" onclick={() => void exportCurrentMarkdown()} data-testid="doc-export-md-btn">
            {tf("docs.export_md_btn")}
          </button>
          <a
            class="nk-button"
            href={`/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/export/docx`}
            onclick={handleDocxExportClick}
            data-testid="doc-export-docx-link"
          >
            {tf("docs.export_docx_btn")}
          </a>
          <button type="button" class="nk-button" onclick={() => void loadPaginatedPreview()} data-testid="doc-preview-pages-btn">
            {tf("docs.preview_pages_btn")}
          </button>
          <a
            class="nk-button"
            href={`/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/export/pdf`}
            onclick={handlePdfExportClick}
            data-testid="doc-export-pdf-link"
          >
            {tf("docs.export_pdf_btn")}
          </a>
          <button type="button" class="nk-button" onclick={() => void toggleFavorite()} data-testid="doc-fav-btn">
            {favoriteUids.includes(activeDoc.doc_uid) ? tf("docs.unfavorite_btn") : tf("docs.favorite_btn")}
          </button>
          {#if canWrite}
            <button type="button" class="nk-button" onclick={() => void togglePin()} data-testid="doc-pin-btn">
              {activeDoc.is_pinned ? tf("docs.unpin_btn") : tf("docs.pin_btn")}
            </button>
            <button type="button" class="nk-button" onclick={() => void duplicateActiveDoc()} data-testid="doc-copy-btn">
              {tf("docs.copy_btn")}
            </button>
            <button type="button" class="nk-button" onclick={() => void markAsTemplate()} data-testid="doc-template-btn">
              {tf("docs.template_btn")}
            </button>
          {/if}
        </div>
      </div>

      {#if docFreshness?.source_updated}
        <section
          class="nk-doc-freshness-banner"
          role="alert"
          aria-label={t("ai.doc.source_updated_title")}
          data-testid="doc-source-updated-banner"
        >
          <div class="nk-row" style="justify-content: space-between;">
            <strong>{t("ai.doc.source_updated_title")}</strong>
            <button
              type="button"
              class="nk-button nk-button-primary"
              disabled={refreshingReport}
              data-testid="doc-refresh-report-btn"
              onclick={() => void handleRefreshReportPreview()}
            >
              {refreshingReport ? t("ai.doc.refreshing_report") : t("ai.doc.refresh_report_btn")}
            </button>
          </div>
          <p style="margin: 0.3rem 0 0 0; font-size: 0.85rem;">
            {t("ai.doc.source_updated_desc")}
          </p>
          {#if docFreshness.stale_sources.length > 0}
            <ul style="margin: 0.3rem 0 0 0; padding-left: 1.1rem; font-size: 0.83rem;">
              {#each docFreshness.stale_sources as st, idx (`${idx}:${st.resource_uid}`)}
                <li>
                  {t("ai.doc.source_stale_item", {
                    kind: st.resource_kind,
                    uid: st.resource_uid,
                    bound: String(st.bound_version),
                    current: String(st.current_version ?? t("ai.plan.none")),
                  })}
                </li>
              {/each}
            </ul>
          {/if}
        </section>
      {/if}

      {#if docFreshness && docFreshness.unconfirmed_inferences.length > 0}
        <section
          class="nk-doc-inferences-box"
          aria-label={t("ai.doc.inferences_title")}
          data-testid="doc-unconfirmed-inferences"
        >
          <strong>{t("ai.doc.inferences_title")}</strong>
          <ul style="margin: 0.25rem 0 0 0; padding-left: 1.1rem; font-size: 0.84rem;">
            {#each docFreshness.unconfirmed_inferences as inf, idx (`${idx}:${inf}`)}
              <li>
                <span class="nk-doc-inf-pill">{t("ai.doc.inference_badge")}</span>
                {inf}
              </li>
            {/each}
          </ul>
        </section>
      {/if}

      {#if docAiToolsOpen && AiDocToolsComp}
        <AiDocToolsComp
          {t}
          {projectUid}
          mode="doc"
          docUid={activeDoc.doc_uid}
          blocks={editBlocks}
          onOpenPlan={(planUid: string) => void openPlanFromDoc(planUid)}
          onClose={() => (docAiToolsOpen = false)}
        />
      {/if}

      <div class="docs-lease-bar" data-testid="doc-lease-status">
        {#if leaseTakenOver}
          <div class="nk-alert-error" role="alert" data-testid="doc-takeover-banner">
            <span>{tf("docs.lease_taken_over")}</span>
            <button type="button" class="nk-button" onclick={saveAsLocalDraft} data-testid="doc-save-local-draft-btn">
              {tf("docs.save_draft_local")}
            </button>
            <button type="button" class="nk-button" onclick={() => void openDoc(activeDoc!.doc_uid)} data-testid="doc-reload-latest-btn">
              {tf("docs.reload_latest")}
            </button>
          </div>
        {:else if lockedByOther}
          <div class="nk-alert-error" role="status" data-testid="doc-locked-banner">
            <span>{tf("docs.lease_locked_by", { holder: lockedByOther })}</span>
            {#if isProjectAdmin}
              <input
                class="nk-input"
                type="text"
                aria-label={tf("docs.lease_takeover_reason")}
                placeholder={tf("docs.lease_takeover_reason")}
                bind:value={takeoverReason}
                data-testid="doc-takeover-reason-input"
              />
              <button type="button" class="nk-button" onclick={() => void adminTakeover()} data-testid="doc-takeover-btn">
                {tf("docs.lease_takeover_btn")}
              </button>
            {/if}
          </div>
        {:else if canEditActive}
          <span class="nk-muted">{tf("docs.lease_holding")}</span>
        {:else}
          <span class="nk-muted">{tf("docs.lease_readonly")}</span>
        {/if}
      </div>

      {#if localDraftFound}
        <div class="nk-alert-success" role="status" data-testid="doc-draft-banner">
          <span>{tf("docs.draft_found")}</span>
          <button type="button" class="nk-button" onclick={restoreLocalDraft} data-testid="doc-draft-restore-btn">
            {tf("docs.draft_restore")}
          </button>
          <button type="button" class="nk-button" onclick={discardLocalDraft} data-testid="doc-draft-discard-btn">
            {tf("docs.draft_discard")}
          </button>
        </div>
      {/if}

      {#if errorMsg && !leaseTakenOver}
        <div class="nk-alert-error" role="alert">{errorMsg}</div>
      {/if}
      {#if infoMsg}
        <div class="nk-alert-success" role="status" data-testid="doc-info-banner">{infoMsg}</div>
      {/if}
      {#if exportBlockedMsgId}
        <div class="nk-alert-error" role="alert" data-testid="doc-export-blocked-banner">
          {tf(exportBlockedMsgId)}
        </div>
      {/if}
      {#if exportedMdResult}
        <pre class="docs-diff-box" data-testid="doc-exported-md">{exportedMdResult}</pre>
      {/if}
      {#if paginatedPreview}
        <section class="docs-diff-box" data-testid="doc-paginated-preview">
          <h2>{tf("docs.preview_pages_title", { count: paginatedPreview.page_count })}</h2>
          {#each paginatedPreview.pages as pg (pg.page_no)}
            <div data-testid={`doc-preview-page-${pg.page_no}`}>
              <strong>#{pg.page_no}</strong>
              {#each pg.lines as ln, li (li)}
                <p style="margin: 2px 0;">{ln.text}</p>
              {/each}
            </div>
          {/each}
        </section>
      {/if}

      {#if canEditActive}
        <div class="nk-row" style="margin: 8px 0;">
          <input
            class="nk-input"
            type="text"
            aria-label={tf("docs.snapshot_name_placeholder")}
            placeholder={tf("docs.snapshot_name_placeholder")}
            bind:value={snapshotName}
            data-testid="doc-snapshot-name-input"
          />
          <button
            type="button"
            class="nk-button"
            disabled={!snapshotName.trim()}
            onclick={() => void persistSave("named")}
            data-testid="doc-snapshot-save-btn"
          >
            {tf("docs.snapshot_save_btn")}
          </button>
        </div>
      {/if}

      {#if EditorComp}
        <EditorComp
          {tf}
          {projectUid}
          blocks={editBlocks}
          editable={canEditActive}
          {fullscreen}
          onToggleFullscreen={toggleFullscreen}
          onChange={handleBlocksChanged}
        />
      {/if}

      <DocTableRefsPanel
        {tf}
        {projectUid}
        docUid={activeDoc.doc_uid}
        {canWrite}
        defaultBlockUid={editBlocks[0]?.block_uid ?? ""}
        onRefsChanged={clearExportBlockedBanner}
      />

      <section class="docs-extras-grid">
        <div class="docs-extra-box" data-testid="doc-links-panel">
          <h2>{tf("docs.links_title")}</h2>
          {#if canWrite}
            <div class="nk-row">
              <input
                class="nk-input"
                type="text"
                aria-label={tf("docs.link_target_placeholder")}
                placeholder={tf("docs.link_target_placeholder")}
                bind:value={newLinkTarget}
                data-testid="doc-link-target-input"
              />
              <button type="button" class="nk-button" onclick={() => void addReferenceLink()} data-testid="doc-link-add-btn">
                {tf("docs.link_add_btn")}
              </button>
            </div>
          {/if}
          <ul data-testid="doc-links-list">
            {#each docLinks as lnk (lnk.link_uid)}
              <li>{lnk.target_type}: {lnk.live_title ?? lnk.snapshot_title} ({lnk.live_status})</li>
            {/each}
          </ul>
          <h3>{tf("docs.backlinks_title")}</h3>
          <ul data-testid="doc-backlinks-list">
            {#each docBacklinks as bl (bl.link_uid)}
              <li>{bl.source_doc_title}</li>
            {/each}
          </ul>
        </div>

        <div class="docs-extra-box" data-testid="doc-comments-panel">
          <h2>{tf("docs.comments_title")}</h2>
          {#if canWrite}
            <div class="nk-row">
              <input
                class="nk-input"
                type="text"
                aria-label={tf("docs.comment_placeholder")}
                placeholder={tf("docs.comment_placeholder")}
                bind:value={newCommentBody}
                data-testid="doc-comment-input"
              />
              <button type="button" class="nk-button" onclick={() => void addParagraphComment()} data-testid="doc-comment-add-btn">
                {tf("docs.comment_add_btn")}
              </button>
            </div>
          {/if}
          <ul data-testid="doc-comments-list">
            {#each docComments as cm (cm.comment_uid)}
              <li data-testid={`doc-cmt-${cm.comment_uid}`}>
                <span>{cm.body}</span>
                {#if cm.anchor_stale}
                  <span class="nk-muted">{tf("docs.comment_anchor_stale")}</span>
                {/if}
                {#if canWrite}
                  <button
                    type="button"
                    class="nk-button"
                    onclick={() => void toggleCommentResolved(cm.comment_uid, cm.status === "resolved")}
                    data-testid={`doc-cmt-toggle-${cm.comment_uid}`}
                  >
                    {cm.status === "resolved" ? tf("docs.comment_reopen") : tf("docs.comment_resolve")}
                  </button>
                {/if}
              </li>
            {/each}
          </ul>
        </div>
      </section>

      {#if versionsOpen}
        <section class="docs-versions-panel" data-testid="doc-versions-panel">
          <h2>{tf("docs.versions_title")}</h2>
          <ul>
            {#each versions as v (v.version_no)}
              <li data-testid={`doc-ver-${v.version_no}`}>
                <span>v{v.version_no} ({v.save_kind})</span>
                {#if v.snapshot_name}
                  <strong>[{v.snapshot_name}]</strong>
                {/if}
                {#if v.has_compressed_snapshot}
                  <span class="nk-muted">{tf("docs.version_snapshot_badge")}</span>
                {/if}
                <button type="button" class="nk-button" onclick={() => void showDiff(v.version_no)} data-testid={`doc-diff-${v.version_no}`}>
                  {tf("docs.version_diff_btn")}
                </button>
                {#if canEditActive && v.version_no !== activeDoc.current_version}
                  <button type="button" class="nk-button" onclick={() => void restoreVersion(v.version_no)} data-testid={`doc-restore-${v.version_no}`}>
                    {tf("docs.version_restore_btn")}
                  </button>
                {/if}
              </li>
            {/each}
          </ul>

          {#if activeDiff}
            <div class="docs-diff-box" data-testid="doc-diff-box">
              <h3>{tf("docs.diff_title", { from: activeDiff.from_version, to: activeDiff.to_version })}</h3>
              {#if activeDiff.items.length === 0}
                <p class="nk-muted">{tf("docs.diff_empty")}</p>
              {:else}
                <ul>
                  {#each activeDiff.items as item (item.block_uid + item.change)}
                    <li>
                      <code>{item.block_uid}</code> ({item.change}): {item.before_text ?? ""} → {item.after_text ?? ""}
                    </li>
                  {/each}
                </ul>
              {/if}
            </div>
          {/if}
        </section>
      {/if}
    </div>
  {/if}
</section>

<style>
  .docs-fullscreen {
    position: fixed;
    inset: 0;
    z-index: 900;
    background: var(--nk-bg);
    color: var(--nk-text);
    overflow: auto;
    padding: 16px;
  }
  .docs-list {
    list-style: none;
    padding: 0;
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .docs-open-btn {
    width: 100%;
    display: flex;
    justify-content: space-between;
    padding: 10px 12px;
    border: 1px solid var(--nk-border);
    border-radius: 6px;
    background: var(--nk-surface);
    color: var(--nk-text);
    cursor: pointer;
    text-align: left;
  }
  .docs-lease-bar {
    margin: 6px 0 10px;
    font-size: 0.9rem;
  }
  .docs-versions-panel {
    margin-top: 14px;
    padding-top: 10px;
    border-top: 1px solid var(--nk-border-subtle, var(--nk-border));
  }
  .docs-versions-panel ul {
    list-style: none;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .docs-versions-panel li {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
  }
  .docs-diff-box {
    margin-top: 10px;
    padding: 10px;
    border: 1px solid var(--nk-border);
    border-radius: 6px;
    background: var(--nk-surface-subtle);
    color: var(--nk-text);
  }
  .nk-doc-freshness-banner {
    margin: 0.5rem 0;
    padding: 0.65rem 0.75rem;
    border-radius: 6px;
    background: var(--nk-warning-bg);
    color: var(--nk-warning);
    border: 1px solid var(--nk-warning-border);
  }
  .nk-doc-inferences-box {
    margin: 0.5rem 0;
    padding: 0.55rem 0.7rem;
    border-radius: 6px;
    background: var(--nk-surface-subtle);
    color: var(--nk-text);
    border: 1px solid var(--nk-border);
  }
  .nk-doc-inf-pill {
    display: inline-block;
    padding: 0.1rem 0.4rem;
    border-radius: 999px;
    background: var(--nk-warning-bg);
    color: var(--nk-warning);
    border: 1px solid var(--nk-warning-border);
    font-size: 0.76rem;
    font-weight: 600;
    margin-right: 0.35rem;
  }
</style>

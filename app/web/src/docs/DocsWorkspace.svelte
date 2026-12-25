<script lang="ts">
  import { onDestroy, onMount, type Component } from "svelte";
  import { apiRequest, getCsrfToken, type ApiError } from "../api/client";
  import {
    createBrowserDraftController,
    hasDraftVersionConflict,
    type DraftController,
    type StoredDraft,
  } from "../drafts/draftStore";
  import { formatFeatureMessage, loadFeatureCatalog } from "../i18n/feature";
  import type { Locale, MessageCatalog, MessageParams } from "../i18n/index";
  import type { DocBlockDTO } from "./ProseMirrorEditor.svelte";
  import DocVersionsDrawer, {
    type DocDiff,
    type DocVersionEntry,
  } from "./DocVersionsDrawer.svelte";
  import DocCollabDrawer, {
    type CollabTab,
    type DocBacklinkItem,
    type DocCommentItem,
    type DocLinkItem,
  } from "./DocCollabDrawer.svelte";
  import Icon from "../ui/Icon.svelte";
  import ActionMenu, { type ActionMenuItem } from "../ui/ActionMenu.svelte";
  import Popover from "../ui/Popover.svelte";
  import SlideDrawer from "../ui/SlideDrawer.svelte";
  import { liquidGlass, spotlight } from "../ui/liquidGlass";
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
    is_sensitive?: boolean;
    disable_local_draft?: boolean;
  }

  let {
    t,
    locale,
    projectUid,
    userUid,
    canWrite,
    isProjectAdmin,
    initialDocUid = null,
    disableLocalDraft = false,
    onNavigate,
  }: {
    t: Translator;
    locale: Locale;
    projectUid: string;
    userUid: string;
    canWrite: boolean;
    isProjectAdmin: boolean;
    initialDocUid?: string | null;
    disableLocalDraft?: boolean;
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

  let docsCatalog = $state.raw<MessageCatalog>({});
  const tf = $derived((id: string, params?: MessageParams) =>
    formatFeatureMessage(locale, docsCatalog, t, id, params),
  );

  // List state
  let docs = $state<DocSummary[]>([]);
  let folders = $state<Array<{ folder_uid: string; name: string }>>([]);
  let newFolderName = $state("");
  let favoriteUids = $state<string[]>([]);
  let loadingList = $state(true);
  let newTitle = $state("");
  let listViewMode = $state<"grid" | "list">("grid");
  let activeFilter = $state<string>("all"); // "all" | "favorites" | `folder:${uid}`
  let createPopoverOpen = $state(false);
  let folderDrawerOpen = $state(false);
  let importDrawerOpen = $state(false);

  // Active document state
  let activeDoc = $state<DocDetail | null>(null);
  let docLinks = $state<DocLinkItem[]>([]);
  let docBacklinks = $state<DocBacklinkItem[]>([]);
  let docComments = $state<DocCommentItem[]>([]);
  let tableRefsCount = $state(0);
  let newLinkTarget = $state("");
  let newCommentBody = $state("");
  let importMdText = $state("");
  let importPreview = $state<{
    suggested_title: string;
    blocks: unknown[];
    issues: Array<{ location: string; kind: string; detail: string }>;
  } | null>(null);
  let exportedMdResult = $state<string | null>(null);
  let copiedMd = $state(false);
  let exportBlockedMsgId = $state<string | null>(null);
  let paginatedPreview = $state<{
    page_count: number;
    pages: Array<{ page_no: number; lines: Array<{ text: string; kind: string }> }>;
  } | null>(null);
  let editTitle = $state("");
  let editBlocks = $state.raw<DocBlockDTO[]>([]);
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
  let localDraftRecord = $state<StoredDraft | null>(null);
  let draftConfirmOverwrite = $state(false);
  let projectDisableLocalDraft = $state(false);
  let docHasSensitiveRefs = $state(false);
  let lastSyncedRouteDocUid = $state<string | null>(null);

  const effectiveDisableLocalDraft = $derived(
    Boolean(
      disableLocalDraft ||
        projectDisableLocalDraft ||
        docHasSensitiveRefs ||
        activeDoc?.disable_local_draft ||
        activeDoc?.is_sensitive,
    ),
  );

  const draftVersionConflict = $derived(
    Boolean(activeDoc && hasDraftVersionConflict(localDraftRecord, activeDoc.current_version)),
  );

  let collabOpen = $state(false);
  let collabTab = $state<CollabTab>("table_refs");
  let showToc = $state(true);

  let EditorComp = $state<Component<any> | null>(null);
  let editorInstance = $state<any>(null);
  let autoSaveTimer: ReturnType<typeof setTimeout> | null = null;
  let draftSaveTimer: ReturnType<typeof setTimeout> | null = null;
  let renewTimer: ReturnType<typeof setInterval> | null = null;

  const canEditActive = $derived(Boolean(activeDoc && canWrite && leaseToken && !leaseTakenOver));

  const isActiveFav = $derived(Boolean(activeDoc && favoriteUids.includes(activeDoc.doc_uid)));

  const totalCollabCount = $derived(tableRefsCount + docComments.length + docLinks.length + docBacklinks.length);

  const filteredDocs = $derived.by(() => {
    let list = docs;
    if (activeFilter === "favorites") {
      list = list.filter((d) => favoriteUids.includes(d.doc_uid));
    } else if (activeFilter.startsWith("folder:")) {
      const fuid = activeFilter.slice(7);
      list = list.filter((d) => d.folder_uid === fuid);
    }
    return [...list].sort((a, b) => {
      if (a.is_pinned !== b.is_pinned) return a.is_pinned ? -1 : 1;
      return (b.updated_at_ms ?? 0) - (a.updated_at_ms ?? 0);
    });
  });

  const listMoreItems = $derived.by<ActionMenuItem[]>(() => {
    const items: ActionMenuItem[] = [];
    if (canWrite) {
      items.push(
        {
          id: "new-folder",
          label: tf("docs.folder_create"),
          icon: "folder",
          testid: "doc-open-folder-drawer-btn",
          onSelect: () => {
            folderDrawerOpen = true;
          },
        },
        {
          id: "import-md",
          label: tf("docs.import_md_menu"),
          icon: "upload",
          testid: "doc-open-import-drawer-btn",
          onSelect: () => {
            importDrawerOpen = true;
          },
        },
      );
    }
    return items;
  });

  const editorAiItems = $derived<ActionMenuItem[]>([
    {
      id: "ai-tools",
      label: t("ai.doc.tools_open_btn"),
      icon: "sparkles",
      active: docAiToolsOpen,
      testid: "doc-ai-tools-btn",
      onSelect: () => toggleDocAiTools(),
    },
    {
      id: "doc-to-tasks",
      label: convertingDocToTasks
        ? t("ai.planning.doc_to_tasks_busy")
        : t("ai.planning.doc_to_tasks_btn"),
      icon: "check-square",
      disabled: convertingDocToTasks,
      testid: "doc-to-tasks-btn",
      onSelect: () => void handleDocToTasks(),
    },
  ]);

  const editorMoreItems = $derived.by<ActionMenuItem[]>(() => {
    if (!activeDoc) return [];
    const items: ActionMenuItem[] = [
      {
        id: "favorite",
        label: isActiveFav ? tf("docs.unfavorite_btn") : tf("docs.favorite_btn"),
        icon: "star",
        active: isActiveFav,
        testid: "doc-fav-btn",
        onSelect: () => void toggleFavorite(),
      },
    ];
    if (canWrite) {
      items.push({
        id: "pin",
        label: activeDoc.is_pinned ? tf("docs.unpin_btn") : tf("docs.pin_btn"),
        icon: "pin",
        active: activeDoc.is_pinned,
        testid: "doc-pin-btn",
        onSelect: () => void togglePin(),
      });
    }
    items.push(
      {
        id: "versions",
        label: tf("docs.versions_toggle"),
        icon: "history",
        hint: `v${activeDoc.current_version}`,
        testid: "doc-versions-btn",
        onSelect: () => void openVersionsDrawer(),
      },
      {
        id: "export-md",
        label: tf("docs.export_md_btn"),
        icon: "download",
        dividerBefore: true,
        testid: "doc-export-md-btn",
        onSelect: () => void exportCurrentMarkdown(),
      },
      {
        id: "preview-pages",
        label: tf("docs.preview_pages_btn"),
        icon: "printer",
        testid: "doc-preview-pages-btn",
        onSelect: () => void loadPaginatedPreview(),
      },
    );
    if (canWrite) {
      items.push(
        {
          id: "copy",
          label: tf("docs.copy_btn"),
          icon: "copy",
          dividerBefore: true,
          testid: "doc-copy-btn",
          onSelect: () => void duplicateActiveDoc(),
        },
        {
          id: "template",
          label: tf("docs.template_btn"),
          icon: "layers",
          testid: "doc-template-btn",
          onSelect: () => void markAsTemplate(),
        },
      );
    }
    return items;
  });

  $effect(() => {
    const loc = locale;
    void loadFeatureCatalog("docs", loc)
      .then((cat) => {
        docsCatalog = cat;
      })
      .catch(() => {});
  });

  function formatShortDate(ms: number): string {
    if (!ms) return "";
    try {
      const d = new Date(ms);
      return d.toLocaleDateString(locale === "zh-CN" ? "zh-CN" : "en-US", {
        month: "short",
        day: "numeric",
      });
    } catch {
      return "";
    }
  }

  function draftCtrlFor(docUid: string): DraftController {
    return createBrowserDraftController(userUid, `doc:${docUid}`, effectiveDisableLocalDraft);
  }

  $effect(() => {
    const policyDisabled = effectiveDisableLocalDraft;
    if (policyDisabled && activeDoc) {
      draftCtrlFor(activeDoc.doc_uid).setSensitivePolicy(true);
      localDraftFound = null;
      localDraftRecord = null;
      draftConfirmOverwrite = false;
    }
  });

  async function loadProjectSensitivePolicy(): Promise<void> {
    try {
      const res = await apiRequest<{
        config?: {
          allowed_actions_policy?: { allow_draft?: boolean };
          disable_local_draft?: boolean;
        };
      }>(`/api/v1/projects/${encodeURIComponent(projectUid)}/ai-config`);
      projectDisableLocalDraft = Boolean(
        res.config?.disable_local_draft === true ||
          res.config?.allowed_actions_policy?.allow_draft === false,
      );
    } catch {
      projectDisableLocalDraft = false;
    }
  }

  function clearTimers(): void {
    if (autoSaveTimer) {
      clearTimeout(autoSaveTimer);
      autoSaveTimer = null;
    }
    if (draftSaveTimer) {
      clearTimeout(draftSaveTimer);
      draftSaveTimer = null;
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
      errorMsg =
        e && typeof e === "object" && "message_id" in e ? tf((e as ApiError).message_id) : tf("system.error.internal");
    } finally {
      loadingList = false;
    }
  }

  async function createFolder(): Promise<void> {
    const name = newFolderName.trim();
    if (!name || !canWrite) return;
    errorMsg = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/doc-folders`, {
        method: "POST",
        csrf: true,
        body: { name },
      });
      newFolderName = "";
      await loadList();
    } catch (e) {
      errorMsg =
        e && typeof e === "object" && "message_id" in e ? tf((e as ApiError).message_id) : tf("system.error.internal");
    }
  }

  async function loadDocExtras(docUid: string): Promise<void> {
    try {
      const [lRes, bRes, cRes, trRes] = await Promise.all([
        apiRequest<{ links: DocLinkItem[] }>(`/api/v1/docs/${encodeURIComponent(docUid)}/links`),
        apiRequest<{ backlinks: DocBacklinkItem[] }>(
          `/api/v1/docs/backlinks?target_type=document&target_uid=${encodeURIComponent(docUid)}`,
        ),
        apiRequest<{ comments: DocCommentItem[] }>(`/api/v1/docs/${encodeURIComponent(docUid)}/comments`),
        apiRequest<{
          table_refs: Array<{ redacted_field_uids?: string[] }>;
        }>(`/api/v1/docs/${encodeURIComponent(docUid)}/table-refs`),
      ]);
      docLinks = lRes.links;
      docBacklinks = bRes.backlinks;
      docComments = cRes.comments;
      const refsList = Array.isArray(trRes.table_refs) ? trRes.table_refs : [];
      tableRefsCount = refsList.length;
      docHasSensitiveRefs = refsList.some(
        (r) => Array.isArray(r?.redacted_field_uids) && r.redacted_field_uids.length > 0,
      );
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
    infoMsg = tf("docs.template_saved");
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
    importDrawerOpen = false;
    await loadList();
    await openDoc(res.document.doc_uid);
  }

  function handleTableRefsChanged(nextCount?: number): void {
    exportBlockedMsgId = null;
    if (typeof nextCount === "number") {
      tableRefsCount = nextCount;
    }
  }

  async function exportCurrentMarkdown(): Promise<void> {
    if (!activeDoc) return;
    errorMsg = null;
    exportBlockedMsgId = null;
    copiedMd = false;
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

  async function copyExportedMarkdown(): Promise<void> {
    if (!exportedMdResult) return;
    try {
      await navigator.clipboard.writeText(exportedMdResult);
      copiedMd = true;
      setTimeout(() => {
        copiedMd = false;
      }, 2000);
    } catch {
      // Ignore clipboard permission denial.
    }
  }

  function downloadExportedMarkdown(): void {
    if (!exportedMdResult || !activeDoc) return;
    const blob = new Blob([exportedMdResult], { type: "text/markdown;charset=utf-8" });
    const objUrl = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = objUrl;
    a.download = `${activeDoc.title || activeDoc.doc_uid}.md`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(objUrl), 5000);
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

  function handleDocxExportClick(event: MouseEvent, closeMenu?: () => void): void {
    closeMenu?.();
    void handleBinaryExportClick(event, "docx");
  }

  function handlePdfExportClick(event: MouseEvent, closeMenu?: () => void): void {
    closeMenu?.();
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

  async function createDoc(titleOverride?: string): Promise<void> {
    const title = (titleOverride ?? newTitle).trim() || tf("docs.untitled_doc");
    if (!canWrite) return;
    errorMsg = null;
    try {
      const folderUid = activeFilter.startsWith("folder:") ? activeFilter.slice(7) : null;
      const res = await apiRequest<{ document: DocDetail }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/docs`,
        {
          method: "POST",
          csrf: true,
          body: {
            title,
            ...(folderUid ? { folder_uid: folderUid } : {}),
            blocks: [
              {
                block_type: "paragraph",
                attrs: {},
                content: [],
              },
            ],
          },
        },
      );
      newTitle = "";
      createPopoverOpen = false;
      await loadList();
      await openDoc(res.document.doc_uid);
    } catch (e) {
      errorMsg =
        e && typeof e === "object" && "message_id" in e ? tf((e as ApiError).message_id) : tf("system.error.internal");
    }
  }

  async function ensureEditorLoaded(): Promise<void> {
    if (!EditorComp) {
      const mod = await import("./ProseMirrorEditor.svelte");
      EditorComp = mod.default;
    }
  }

  function extractLeaseHolderLabel(e: unknown): string {
    if (e && typeof e === "object") {
      const apiErr = e as Partial<ApiError>;
      const details =
        apiErr.details && typeof apiErr.details === "object"
          ? (apiErr.details as Record<string, unknown>)
          : null;
      if (typeof details?.holder_uid === "string" && details.holder_uid.trim()) {
        return details.holder_uid.trim();
      }
      if (typeof details?.detail === "string" && details.detail.trim()) {
        const cleaned = details.detail.replace(/^locked by\s+/i, "").trim();
        if (cleaned) return cleaned;
      }
      if (typeof apiErr.message === "string" && apiErr.message.trim()) {
        const m = /locked by\s+(\S+)/i.exec(apiErr.message);
        if (m?.[1]) return m[1];
      }
    }
    return tf("docs.lease_unknown_holder");
  }

  async function openDoc(docUid: string, opts: { syncUrl?: boolean } = {}): Promise<void> {
    const syncUrl = opts.syncUrl ?? true;
    await releaseCurrentLease();
    errorMsg = null;
    infoMsg = null;
    exportBlockedMsgId = null;
    exportedMdResult = null;
    paginatedPreview = null;
    lockedByOther = null;
    leaseTakenOver = false;
    versionsOpen = false;
    collabOpen = false;
    activeDiff = null;
    localDraftFound = null;
    localDraftRecord = null;
    draftConfirmOverwrite = false;
    docHasSensitiveRefs = false;
    tableRefsCount = 0;

    await ensureEditorLoaded();
    try {
      const res = await apiRequest<{ document: DocDetail }>(`/api/v1/docs/${encodeURIComponent(docUid)}`);
      activeDoc = res.document;
      lastSyncedRouteDocUid = res.document.doc_uid;
      if (syncUrl) {
        onNavigate?.(
          `/projects/${encodeURIComponent(projectUid)}/docs/${encodeURIComponent(res.document.doc_uid)}`,
        );
      }
      editTitle = res.document.title;
      editBlocks = res.document.blocks;
      saveState = "idle";

      if (canWrite) {
        await tryAcquireLease(docUid);
      }
      await loadDocExtras(docUid);

      if (!effectiveDisableLocalDraft) {
        const existingDraft = await draftCtrlFor(docUid).loadLocalAsync();
        if (existingDraft && activeDoc?.doc_uid === docUid) {
          localDraftRecord = existingDraft;
          localDraftFound = existingDraft.content;
        }
      }
    } catch (e) {
      errorMsg =
        e && typeof e === "object" && "message_id" in e ? tf((e as ApiError).message_id) : tf("system.error.internal");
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
    } catch (e: unknown) {
      if (e && typeof e === "object" && "status" in e && (e as ApiError).status === 423) {
        leaseToken = null;
        lockedByOther = extractLeaseHolderLabel(e);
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
      errorMsg =
        e && typeof e === "object" && "message_id" in e ? tf((e as ApiError).message_id) : tf("system.error.internal");
    }
  }

  function persistLocalDraftNow(): DraftController | null {
    if (!activeDoc) return null;
    const ctrl = draftCtrlFor(activeDoc.doc_uid);
    const payload = JSON.stringify({ title: editTitle, blocks: editBlocks });
    ctrl.saveLocal(payload, Date.now(), activeDoc.current_version);
    return ctrl;
  }

  function scheduleDraftAndAutoSave(): void {
    if (!activeDoc) return;
    if (draftSaveTimer) clearTimeout(draftSaveTimer);
    draftSaveTimer = setTimeout(() => {
      draftSaveTimer = null;
      persistLocalDraftNow();
    }, 350);

    if (!canEditActive) return;
    if (autoSaveTimer) clearTimeout(autoSaveTimer);
    autoSaveTimer = setTimeout(() => {
      autoSaveTimer = null;
      void persistSave("auto");
    }, 2500);
  }

  function handleBlocksChanged(nextBlocks: DocBlockDTO[]): void {
    editBlocks = nextBlocks;
    saveState = "dirty";
    scheduleDraftAndAutoSave();
  }

  function handleTitleInput(): void {
    saveState = "dirty";
    scheduleDraftAndAutoSave();
  }

  async function persistSave(kind: "manual" | "auto" | "named"): Promise<void> {
    if (!activeDoc || !leaseToken) return;
    if (autoSaveTimer) {
      clearTimeout(autoSaveTimer);
      autoSaveTimer = null;
    }
    if (draftSaveTimer) {
      clearTimeout(draftSaveTimer);
      draftSaveTimer = null;
    }
    if (typeof navigator !== "undefined" && navigator.onLine === false) {
      persistLocalDraftNow();
      saveState = "failed";
      return;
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
      await draftCtrlFor(activeDoc.doc_uid).clearLocalAsync();
      localDraftFound = null;
      localDraftRecord = null;
      draftConfirmOverwrite = false;
    } catch (e: any) {
      saveState = "failed";
      // Immediately persist uncommitted edits locally when offline, network fails, or 423 lease lost!
      persistLocalDraftNow();
      if (e && (e.status === 423 || e.code === "LEASE_INVALID_OR_EXPIRED")) {
        leaseTakenOver = true;
        leaseToken = null;
        clearTimers();
        errorMsg = tf("docs.lease_taken_over");
      } else {
        errorMsg =
          e && typeof e === "object" && "message_id" in e ? tf((e as ApiError).message_id) : tf("docs.save_status_failed");
      }
    }
  }

  function saveAsLocalDraft(): void {
    if (!activeDoc) return;
    const payload = JSON.stringify({ title: editTitle, blocks: editBlocks });
    const res = draftCtrlFor(activeDoc.doc_uid).saveLocal(
      payload,
      Date.now(),
      activeDoc.current_version,
    );
    infoMsg =
      res.reason === "sensitive_policy_disabled"
        ? tf("docs.draft_policy_disabled")
        : tf("docs.draft_saved");
  }

  function applyLocalDraftRestore(): void {
    if (!activeDoc || !localDraftFound) return;
    try {
      const parsed = JSON.parse(localDraftFound) as { title?: string; blocks?: DocBlockDTO[] };
      if (typeof parsed.title === "string") editTitle = parsed.title;
      if (Array.isArray(parsed.blocks)) editBlocks = parsed.blocks;
      saveState = "dirty";
      localDraftFound = null;
      localDraftRecord = null;
      draftConfirmOverwrite = false;
    } catch {
      localDraftFound = null;
      localDraftRecord = null;
      draftConfirmOverwrite = false;
    }
  }

  function restoreLocalDraft(): void {
    if (!activeDoc || !localDraftFound) return;
    if (draftVersionConflict && !draftConfirmOverwrite) {
      draftConfirmOverwrite = true;
      return;
    }
    applyLocalDraftRestore();
  }

  function discardLocalDraft(): void {
    if (!activeDoc) return;
    void draftCtrlFor(activeDoc.doc_uid).clearLocalAsync();
    localDraftFound = null;
    localDraftRecord = null;
    draftConfirmOverwrite = false;
  }

  async function loadVersions(): Promise<void> {
    if (!activeDoc) return;
    const res = await apiRequest<{ versions: DocVersionEntry[] }>(
      `/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/versions`,
    );
    versions = res.versions;
  }

  async function openVersionsDrawer(): Promise<void> {
    versionsOpen = true;
    await loadVersions();
  }

  function openCollabDrawer(tab: CollabTab): void {
    collabTab = tab;
    collabOpen = true;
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
      const res = await apiRequest<{
        receipt: { version_no: number; title?: string; blocks: DocBlockDTO[]; plain_text: string };
      }>(`/api/v1/docs/${encodeURIComponent(activeDoc.doc_uid)}/restore`, {
        method: "POST",
        csrf: true,
        body: {
          lease_token: leaseToken,
          expected_version: activeDoc.current_version,
          target_version: targetVer,
        },
      });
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
    } catch (e: unknown) {
      if (e && typeof e === "object" && "message_id" in e) {
        const apiErr = e as ApiError;
        errorMsg = tf(apiErr.message_id);
      } else {
        errorMsg = tf("docs.save_status_failed");
      }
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

  async function backToList(opts: { syncUrl?: boolean } = {}): Promise<void> {
    const syncUrl = opts.syncUrl ?? true;
    fullscreen = false;
    exportBlockedMsgId = null;
    exportedMdResult = null;
    paginatedPreview = null;
    versionsOpen = false;
    collabOpen = false;
    lastSyncedRouteDocUid = null;
    if (syncUrl) {
      onNavigate?.(`/projects/${encodeURIComponent(projectUid)}/docs`);
    }
    await releaseCurrentLease();
    activeDoc = null;
    docFreshness = null;
    docAiToolsOpen = false;
    await loadList();
  }

  $effect(() => {
    const routeDocUid = initialDocUid ?? null;
    if (routeDocUid) {
      if (lastSyncedRouteDocUid !== routeDocUid && activeDoc?.doc_uid !== routeDocUid) {
        lastSyncedRouteDocUid = routeDocUid;
        void openDoc(routeDocUid, { syncUrl: false });
      }
    } else if (lastSyncedRouteDocUid !== null && activeDoc !== null) {
      lastSyncedRouteDocUid = null;
      void backToList({ syncUrl: false });
    }
  });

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
    void loadProjectSensitivePolicy();
    void loadList();
  });

  onDestroy(() => {
    window.removeEventListener("pagehide", handlePageHide);
    void releaseCurrentLease();
  });
</script>

<section class="docs-root" class:docs-fullscreen={fullscreen} class:liquid-glass-backdrop={fullscreen} data-testid="docs-workspace">
  {#if !activeDoc}
    <!-- ═══════════════════════════════════════════════════════════════════════
         DOCUMENT LIST VIEW (Sweeping iOS 26 Liquid Glass Panel)
         ═══════════════════════════════════════════════════════════════════════ -->
    <div class="docs-list-shell nk-sheet liquid-glass nk-spotlight" use:liquidGlass use:spotlight>
      <header class="docs-list-topbar">
        <div class="docs-list-topbar-left">
          <h2 class="docs-heading">{tf("docs.title")}</h2>
          <span class="nk-badge nk-badge--muted">{tf("docs.docs_count", { count: filteredDocs.length })}</span>
        </div>

        <div class="docs-list-topbar-right">
          <div class="docs-view-switch" role="group" aria-label={tf("docs.view_grid")}>
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              class:is-active={listViewMode === "grid"}
              aria-pressed={listViewMode === "grid"}
              aria-label={tf("docs.view_grid")}
              title={tf("docs.view_grid")}
              onclick={() => (listViewMode = "grid")}
              data-testid="docs-view-grid-btn"
            >
              <Icon name="grid" size={15} />
            </button>
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              class:is-active={listViewMode === "list"}
              aria-pressed={listViewMode === "list"}
              aria-label={tf("docs.view_list")}
              title={tf("docs.view_list")}
              onclick={() => (listViewMode = "list")}
              data-testid="docs-view-list-btn"
            >
              <Icon name="list" size={15} />
            </button>
          </div>

          {#if canWrite}
            <button
              type="button"
              class="nk-btn-ghost"
              class:is-active={docAiGenerateOpen}
              aria-expanded={docAiGenerateOpen}
              onclick={toggleDocAiGenerate}
              data-testid="doc-ai-generate-open-btn"
            >
              <Icon name="sparkles" size={15} />
              <span>{t("ai.doc.generate_open_btn")}</span>
            </button>

            <Popover
              bind:open={createPopoverOpen}
              align="right"
              width="20rem"
              label={tf("docs.create_popover_title")}
              testid="doc-create-popover"
            >
              {#snippet trigger({ toggle, open })}
                <button
                  type="button"
                  class="nk-button nk-button-primary"
                  aria-expanded={open}
                  onclick={toggle}
                  data-testid="doc-new-popover-btn"
                >
                  <Icon name="plus" size={15} />
                  <span>{tf("docs.create_btn")}</span>
                </button>
              {/snippet}
              {#snippet children({ close })}
                <form
                  class="docs-create-form"
                  onsubmit={(e) => {
                    e.preventDefault();
                    void createDoc();
                  }}
                >
                  <div class="docs-pop-title">{tf("docs.create_popover_title")}</div>
                  <input
                    class="nk-input"
                    type="text"
                    aria-label={tf("docs.new_title_placeholder")}
                    placeholder={tf("docs.new_title_placeholder")}
                    bind:value={newTitle}
                    data-testid="doc-new-title-input"
                  />
                  <div class="docs-pop-actions">
                    <button
                      type="button"
                      class="nk-btn-ghost"
                      onclick={() => {
                        close();
                        void createDoc(tf("docs.untitled_doc"));
                      }}
                    >
                      {tf("docs.create_blank")}
                    </button>
                    <button
                      type="submit"
                      class="nk-button nk-button-primary"
                      data-testid="doc-create-btn"
                    >
                      {tf("docs.create_confirm")}
                    </button>
                  </div>
                </form>
              {/snippet}
            </Popover>

            <ActionMenu
              items={listMoreItems}
              label={tf("docs.more_actions")}
              testid="doc-list-more-btn"
            />
          {/if}
        </div>
      </header>

      <nav class="docs-filter-tabs nk-pill-tabs" aria-label={tf("docs.title")} data-testid="doc-folders-list">
        <button
          type="button"
          class="nk-pill-tab"
          class:is-active={activeFilter === "all"}
          aria-pressed={activeFilter === "all"}
          onclick={() => (activeFilter = "all")}
        >
          {tf("docs.filter_all")}
        </button>
        <button
          type="button"
          class="nk-pill-tab"
          class:is-active={activeFilter === "favorites"}
          aria-pressed={activeFilter === "favorites"}
          onclick={() => (activeFilter = "favorites")}
        >
          <Icon name="star" size={14} />
          <span>{tf("docs.filter_favorites")}</span>
          {#if favoriteUids.length > 0}
            <span class="nk-badge nk-badge--muted">{favoriteUids.length}</span>
          {/if}
        </button>
        {#each folders as f (f.folder_uid)}
          <button
            type="button"
            class="nk-pill-tab"
            class:is-active={activeFilter === `folder:${f.folder_uid}`}
            aria-pressed={activeFilter === `folder:${f.folder_uid}`}
            onclick={() => (activeFilter = `folder:${f.folder_uid}`)}
          >
            <Icon name="folder" size={14} />
            <span>{f.name}</span>
          </button>
        {/each}
      </nav>

      {#if docAiGenerateOpen && AiDocToolsComp}
        <div class="docs-inline-panel">
          <AiDocToolsComp
            {t}
            {projectUid}
            mode="generate"
            onOpenPlan={(planUid: string) => void openPlanFromDoc(planUid)}
            onClose={() => (docAiGenerateOpen = false)}
          />
        </div>
      {/if}

      {#if errorMsg}
        <div class="nk-alert-error" role="alert">{errorMsg}</div>
      {/if}

      {#if loadingList}
        <div class="nk-empty-state">
          <p class="nk-muted">{tf("docs.loading_editor")}</p>
        </div>
      {:else if filteredDocs.length === 0}
        <div class="nk-empty-state" data-testid="docs-empty">
          <Icon name="doc" size={32} />
          <p class="nk-empty-state-title">{tf("docs.empty_title")}</p>
          <p class="nk-empty-state-desc">{tf("docs.empty_desc")}</p>
          {#if canWrite}
            <button
              type="button"
              class="nk-button nk-button-primary"
              onclick={() => void createDoc(tf("docs.untitled_doc"))}
            >
              <Icon name="plus" size={15} />
              <span>{tf("docs.create_btn")}</span>
            </button>
          {/if}
        </div>
      {:else if listViewMode === "grid"}
        <div class="docs-grid" data-testid="docs-list">
          {#each filteredDocs as item (item.doc_uid)}
            <button
              type="button"
              class="doc-paper-card nk-spotlight"
              use:spotlight
              onclick={() => void openDoc(item.doc_uid)}
              data-testid={`open-doc-${item.doc_uid}`}
            >
              <div class="doc-card-head">
                <span class="doc-card-icon"><Icon name="doc" size={16} /></span>
                <strong class="doc-card-title">{item.title || tf("docs.untitled_doc")}</strong>
                {#if item.is_pinned || favoriteUids.includes(item.doc_uid)}
                  <span class="doc-card-marks">
                    {#if item.is_pinned}
                      <Icon name="pin" size={13} />
                    {/if}
                    {#if favoriteUids.includes(item.doc_uid)}
                      <Icon name="star" size={13} filled />
                    {/if}
                  </span>
                {/if}
              </div>

              <p class="doc-card-excerpt">
                {item.plain_text_excerpt?.trim() || tf("docs.no_excerpt")}
              </p>

              <div class="doc-card-foot">
                <span>v{item.current_version}</span>
                {#if item.updated_at_ms}
                  <span>{formatShortDate(item.updated_at_ms)}</span>
                {/if}
              </div>
            </button>
          {/each}
        </div>
      {:else}
        <ul class="docs-list-sheet" data-testid="docs-list">
          {#each filteredDocs as item (item.doc_uid)}
            <li class="docs-list-row">
              <button
                type="button"
                class="docs-row-btn"
                onclick={() => void openDoc(item.doc_uid)}
                data-testid={`open-doc-${item.doc_uid}`}
              >
                <span class="doc-card-icon"><Icon name="doc" size={16} /></span>
                <span class="docs-row-title">{item.title || tf("docs.untitled_doc")}</span>
                {#if item.is_pinned}
                  <span class="docs-row-mark" title={tf("docs.filter_pinned")}><Icon name="pin" size={13} /></span>
                {/if}
                {#if favoriteUids.includes(item.doc_uid)}
                  <span class="docs-row-mark is-star" title={tf("docs.filter_favorites")}><Icon name="star" size={13} filled /></span>
                {/if}
                <span class="docs-row-excerpt">{item.plain_text_excerpt?.trim() || ""}</span>
                <span class="docs-row-meta">
                  v{item.current_version}
                  {#if item.updated_at_ms}
                    · {formatShortDate(item.updated_at_ms)}
                  {/if}
                </span>
              </button>
            </li>
          {/each}
        </ul>
      {/if}
    </div>

    <!-- Folder creation drawer -->
    <SlideDrawer
      bind:open={folderDrawerOpen}
      title={tf("docs.folder_create_title")}
      width="24rem"
      testid="doc-folder-drawer"
      closeLabel={tf("docs.close_btn")}
    >
      <form
        class="docs-drawer-form"
        onsubmit={(e) => {
          e.preventDefault();
          void createFolder();
        }}
      >
        <input
          class="nk-input"
          type="text"
          aria-label={tf("docs.folder_placeholder")}
          placeholder={tf("docs.folder_placeholder")}
          bind:value={newFolderName}
          data-testid="doc-folder-input"
        />
        <button
          type="submit"
          class="nk-button nk-button-primary"
          disabled={!newFolderName.trim()}
          data-testid="doc-folder-create-btn"
        >
          {tf("docs.folder_create")}
        </button>
      </form>

      {#if folders.length > 0}
        <ul class="docs-drawer-folders">
          {#each folders as f (f.folder_uid)}
            <li class="docs-drawer-folder-item">
              <Icon name="folder" size={15} />
              <span>{f.name}</span>
            </li>
          {/each}
        </ul>
      {/if}
    </SlideDrawer>

    <!-- Markdown import drawer -->
    <SlideDrawer
      bind:open={importDrawerOpen}
      title={tf("docs.import_md_title")}
      width="34rem"
      testid="doc-import-box"
      closeLabel={tf("docs.close_btn")}
    >
      <div class="docs-import-stack">
        <textarea
          class="nk-input docs-import-textarea"
          rows="8"
          aria-label={tf("docs.import_md_placeholder")}
          placeholder={tf("docs.import_md_placeholder")}
          bind:value={importMdText}
          data-testid="doc-import-md-input"
        ></textarea>
        <div class="nk-row">
          <button
            type="button"
            class="nk-button"
            disabled={!importMdText.trim()}
            onclick={() => void previewMdImport()}
            data-testid="doc-import-preview-btn"
          >
            {tf("docs.import_preview_btn")}
          </button>
          {#if importPreview}
            <button
              type="button"
              class="nk-button nk-button-primary"
              onclick={() => void commitMdImport()}
              data-testid="doc-import-commit-btn"
            >
              {tf("docs.import_commit_btn")}
            </button>
          {/if}
        </div>
        {#if importPreview}
          <div class="docs-preview-card" data-testid="doc-import-preview-panel">
            <strong>{tf("docs.import_issues_title")} ({importPreview.issues.length})</strong>
            {#if importPreview.issues.length > 0}
              <ul>
                {#each importPreview.issues as iss (iss.location + iss.detail)}
                  <li>{iss.location} [{iss.kind}]: {iss.detail}</li>
                {/each}
              </ul>
            {/if}
          </div>
        {/if}
      </div>
    </SlideDrawer>
  {:else}
    <!-- ═══════════════════════════════════════════════════════════════════════
         DOCUMENT EDITOR VIEW (Calm Tower Writing Sheet)
         ═══════════════════════════════════════════════════════════════════════ -->
    <div class="doc-editor-shell">
      <header class="doc-editor-topbar nk-sheet liquid-glass" use:liquidGlass>
        <div class="doc-topbar-left">
          <button
            type="button"
            class="nk-btn-ghost doc-back-btn"
            onclick={() => void backToList()}
            data-testid="doc-back-btn"
          >
            <Icon name="arrow-left" size={16} />
            <span>{tf("docs.back_list")}</span>
          </button>

          <span class="doc-topbar-divider" aria-hidden="true"></span>

          <span class={`doc-save-pill is-${saveState}`} data-testid="doc-save-status">
            <span class="doc-save-dot" aria-hidden="true"></span>
            <span>{tf(`docs.save_status_${saveState}`)}</span>
          </span>

          <button
            type="button"
            class="doc-ver-pill liquid-glass-chip"
            onclick={() => void openVersionsDrawer()}
            data-testid="doc-version-badge"
          >
            {tf("docs.version_label", { version: activeDoc.current_version })}
          </button>
        </div>

        <div class="doc-topbar-right">
          {#if canEditActive}
            <button
              type="button"
              class={saveState === "dirty" || saveState === "failed"
                ? "nk-button nk-button-primary doc-save-cta"
                : "nk-btn-ghost doc-save-cta"}
              disabled={saveState === "saving"}
              onclick={() => void persistSave("manual")}
              data-testid="doc-save-btn"
            >
              {tf("docs.save_manual")}
            </button>
          {/if}

          <ActionMenu
            items={editorAiItems}
            label={tf("docs.ai_menu_label")}
            triggerText="AI"
            triggerIcon="sparkles"
            compact
            testid="doc-ai-menu-btn"
          />

          <button
            type="button"
            class="nk-btn-ghost doc-collab-btn"
            class:is-active={collabOpen}
            aria-expanded={collabOpen}
            onclick={() => openCollabDrawer(tableRefsCount > 0 ? "table_refs" : "comments")}
            data-testid="doc-collab-open-btn"
          >
            <Icon name="panel-right" size={15} />
            <span class="doc-collab-label">{tf("docs.collab_btn")}</span>
            {#if totalCollabCount > 0}
              <span class="nk-badge nk-badge--muted">{totalCollabCount}</span>
            {/if}
          </button>

          <ActionMenu
            items={editorMoreItems}
            label={tf("docs.more_actions")}
            testid="doc-more-menu-btn"
            menuTestid="doc-more-menu"
          >
            {#snippet children({ close })}
              <div class="doc-menu-section">
                <div class="doc-menu-section-label">{tf("docs.export_section_label")}</div>
                <a
                  class="doc-menu-link"
                  href={`/api/v1/docs/${encodeURIComponent(activeDoc!.doc_uid)}/export/docx`}
                  onclick={(e) => handleDocxExportClick(e, close)}
                  data-testid="doc-export-docx-link"
                >
                  <Icon name="download" size={14} />
                  <span>{tf("docs.export_docx_btn")}</span>
                </a>
                <a
                  class="doc-menu-link"
                  href={`/api/v1/docs/${encodeURIComponent(activeDoc!.doc_uid)}/export/pdf`}
                  onclick={(e) => handlePdfExportClick(e, close)}
                  data-testid="doc-export-pdf-link"
                >
                  <Icon name="download" size={14} />
                  <span>{tf("docs.export_pdf_btn")}</span>
                </a>
              </div>
              <div class="doc-menu-lock-meta" data-testid="doc-lease-status">
                <Icon name={canEditActive ? "lock" : "eye"} size={13} />
                <span>{canEditActive ? tf("docs.lease_holding") : tf("docs.lease_readonly")}</span>
              </div>
            {/snippet}
          </ActionMenu>
        </div>
      </header>

      <!-- Contextual alerts (only rendered when triggered) -->
      {#if leaseTakenOver}
        <div class="nk-alert-error doc-banner" role="alert" data-testid="doc-takeover-banner">
          <span>{tf("docs.lease_taken_over")}</span>
          <div class="nk-row">
            <button type="button" class="nk-button" onclick={saveAsLocalDraft} data-testid="doc-save-local-draft-btn">
              {tf("docs.save_draft_local")}
            </button>
            <button
              type="button"
              class="nk-button nk-button-primary"
              onclick={() => void openDoc(activeDoc!.doc_uid)}
              data-testid="doc-reload-latest-btn"
            >
              {tf("docs.reload_latest")}
            </button>
          </div>
        </div>
      {:else if lockedByOther}
        <div class="nk-alert-error doc-banner" role="status" data-testid="doc-locked-banner">
          <span>{tf("docs.lease_locked_by", { holder: lockedByOther })}</span>
          {#if isProjectAdmin}
            <div class="nk-row">
              <input
                class="nk-input doc-takeover-input"
                type="text"
                aria-label={tf("docs.lease_takeover_reason")}
                placeholder={tf("docs.lease_takeover_reason")}
                bind:value={takeoverReason}
                data-testid="doc-takeover-reason-input"
              />
              <button type="button" class="nk-button" onclick={() => void adminTakeover()} data-testid="doc-takeover-btn">
                {tf("docs.lease_takeover_btn")}
              </button>
            </div>
          {/if}
        </div>
      {/if}

      {#if localDraftFound}
        <div
          class={draftVersionConflict ? "nk-alert-error doc-banner" : "nk-alert-success doc-banner"}
          role="status"
          data-testid="doc-draft-banner"
        >
          <span>
            {#if draftVersionConflict && activeDoc && localDraftRecord?.baseVersion !== undefined}
              {tf("docs.draft_version_conflict", {
                draftVersion: localDraftRecord.baseVersion,
                currentVersion: activeDoc.current_version,
              })}
            {:else}
              {tf("docs.draft_found")}
            {/if}
          </span>
          <div class="nk-row">
            {#if draftVersionConflict && draftConfirmOverwrite}
              <button
                type="button"
                class="nk-button nk-button-danger"
                onclick={applyLocalDraftRestore}
                data-testid="doc-draft-confirm-restore-btn"
              >
                {tf("docs.draft_restore_confirm")}
              </button>
              <button
                type="button"
                class="nk-btn-ghost"
                onclick={() => (draftConfirmOverwrite = false)}
              >
                {tf("docs.draft_restore_cancel")}
              </button>
            {:else}
              <button
                type="button"
                class="nk-button nk-button-primary"
                onclick={restoreLocalDraft}
                data-testid="doc-draft-restore-btn"
              >
                {tf("docs.draft_restore")}
              </button>
            {/if}
            <button
              type="button"
              class="nk-btn-ghost"
              onclick={discardLocalDraft}
              data-testid="doc-draft-discard-btn"
            >
              {tf("docs.draft_discard")}
            </button>
          </div>
        </div>
      {/if}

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
          <p class="doc-banner-desc">{t("ai.doc.source_updated_desc")}</p>
          {#if docFreshness.stale_sources.length > 0}
            <ul class="doc-banner-list">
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
          <ul class="doc-banner-list">
            {#each docFreshness.unconfirmed_inferences as inf, idx (`${idx}:${inf}`)}
              <li>
                <span class="nk-badge nk-badge--warn">{t("ai.doc.inference_badge")}</span>
                {inf}
              </li>
            {/each}
          </ul>
        </section>
      {/if}

      {#if errorMsg && !leaseTakenOver}
        <div class="nk-alert-error doc-banner" role="alert">
          <span>{errorMsg}</span>
          <button
            type="button"
            class="nk-icon-btn nk-icon-btn--sm"
            aria-label={tf("docs.close_btn")}
            onclick={() => (errorMsg = null)}
          >
            <Icon name="close" size={14} />
          </button>
        </div>
      {/if}

      {#if infoMsg}
        <div class="nk-alert-success doc-banner" role="status" data-testid="doc-info-banner">
          <span>{infoMsg}</span>
          <button
            type="button"
            class="nk-icon-btn nk-icon-btn--sm"
            aria-label={tf("docs.close_btn")}
            onclick={() => (infoMsg = null)}
          >
            <Icon name="close" size={14} />
          </button>
        </div>
      {/if}

      {#if exportBlockedMsgId}
        <div class="nk-alert-error doc-banner" role="alert" data-testid="doc-export-blocked-banner">
          <span>{tf(exportBlockedMsgId)}</span>
          <button
            type="button"
            class="nk-icon-btn nk-icon-btn--sm"
            aria-label={tf("docs.close_btn")}
            onclick={() => (exportBlockedMsgId = null)}
          >
            <Icon name="close" size={14} />
          </button>
        </div>
      {/if}

      {#if docAiToolsOpen && AiDocToolsComp}
        <div class="docs-inline-panel">
          <AiDocToolsComp
            {t}
            {projectUid}
            mode="doc"
            docUid={activeDoc.doc_uid}
            blocks={editBlocks}
            onOpenPlan={(planUid: string) => void openPlanFromDoc(planUid)}
            onClose={() => (docAiToolsOpen = false)}
          />
        </div>
      {/if}

      <!-- Centered Tower Writing Sheet + Slim Icon Toolbar -->
      {#if EditorComp}
        <EditorComp
          bind:this={editorInstance}
          {tf}
          {projectUid}
          blocks={editBlocks}
          editable={canEditActive}
          {fullscreen}
          bind:showToc
          onToggleFullscreen={toggleFullscreen}
          onChange={handleBlocksChanged}
        >
          {#snippet sheetHeader()}
            <div class="doc-sheet-title-wrap">
              {#if activeDoc!.is_pinned || isActiveFav}
                <div class="doc-sheet-flags">
                  {#if activeDoc!.is_pinned}
                    <span class="nk-badge nk-badge--muted">
                      <Icon name="pin" size={11} />
                      <span>{tf("docs.filter_pinned")}</span>
                    </span>
                  {/if}
                  {#if isActiveFav}
                    <span class="nk-badge nk-badge--accent">
                      <Icon name="star" size={11} filled />
                      <span>{tf("docs.filter_favorites")}</span>
                    </span>
                  {/if}
                </div>
              {/if}
              <input
                class="doc-sheet-title"
                type="text"
                aria-label={tf("docs.new_title_placeholder")}
                placeholder={tf("docs.title_placeholder")}
                disabled={!canEditActive}
                bind:value={editTitle}
                oninput={handleTitleInput}
                onkeydown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    editorInstance?.focusEditor?.();
                  }
                }}
                data-testid="doc-title-input"
              />
            </div>
          {/snippet}

          {#snippet sheetFooter()}
            <div class="doc-sheet-footer-bar">
              <button
                type="button"
                class="doc-footer-pill liquid-glass-chip"
                onclick={() => openCollabDrawer("table_refs")}
                data-testid="doc-footer-refs-btn"
              >
                <Icon name="table" size={14} />
                <span>
                  {tableRefsCount > 0
                    ? tf("docs.table_refs_pill", { count: tableRefsCount })
                    : tf("docs.table_refs_add_pill")}
                </span>
              </button>

              <button
                type="button"
                class="doc-footer-pill liquid-glass-chip"
                onclick={() => openCollabDrawer("comments")}
                data-testid="doc-footer-comments-btn"
              >
                <Icon name="message-square" size={14} />
                <span>
                  {tf("docs.tab_comments")}{docComments.length > 0 ? ` (${docComments.length})` : ""}
                </span>
              </button>

              <button
                type="button"
                class="doc-footer-pill liquid-glass-chip"
                onclick={() => openCollabDrawer("links")}
                data-testid="doc-footer-links-btn"
              >
                <Icon name="link" size={14} />
                <span>
                  {tf("docs.tab_links")}{docLinks.length + docBacklinks.length > 0
                    ? ` (${docLinks.length + docBacklinks.length})`
                    : ""}
                </span>
              </button>
            </div>
          {/snippet}
        </EditorComp>
      {/if}

      <!-- On-demand Drawers -->
      <DocVersionsDrawer
        bind:open={versionsOpen}
        {tf}
        currentVersion={activeDoc.current_version}
        canEdit={canEditActive}
        {versions}
        bind:snapshotName
        {activeDiff}
        onSaveNamed={() => void persistSave("named")}
        onShowDiff={(ver) => void showDiff(ver)}
        onClearDiff={() => (activeDiff = null)}
        onRestore={(ver) => void restoreVersion(ver)}
      />

      <DocCollabDrawer
        bind:open={collabOpen}
        bind:activeTab={collabTab}
        {tf}
        {projectUid}
        docUid={activeDoc.doc_uid}
        {canWrite}
        defaultBlockUid={editBlocks[0]?.block_uid ?? ""}
        {tableRefsCount}
        {docLinks}
        {docBacklinks}
        {docComments}
        bind:newLinkTarget
        bind:newCommentBody
        onAddLink={() => void addReferenceLink()}
        onAddComment={() => void addParagraphComment()}
        onToggleCommentResolved={(cid, resolved) => void toggleCommentResolved(cid, resolved)}
        onTableRefsChanged={handleTableRefsChanged}
      />

      <!-- Markdown export preview drawer -->
      <SlideDrawer
        open={exportedMdResult !== null}
        onClose={() => (exportedMdResult = null)}
        title={tf("docs.export_md_modal_title")}
        width="36rem"
        testid="doc-export-md-drawer"
        closeLabel={tf("docs.close_btn")}
      >
        {#snippet headerActions()}
          <button type="button" class="nk-btn-ghost" onclick={() => void copyExportedMarkdown()}>
            <Icon name="copy" size={14} />
            <span>{copiedMd ? tf("docs.copied_markdown") : tf("docs.copy_markdown")}</span>
          </button>
          <button type="button" class="nk-button nk-button-primary" onclick={downloadExportedMarkdown}>
            <Icon name="download" size={14} />
            <span>{tf("docs.download_markdown")}</span>
          </button>
        {/snippet}
        <pre class="docs-export-pre" data-testid="doc-exported-md">{exportedMdResult ?? ""}</pre>
      </SlideDrawer>

      <!-- Paginated print preview drawer -->
      <SlideDrawer
        open={paginatedPreview !== null}
        onClose={() => (paginatedPreview = null)}
        title={tf("docs.preview_pages_title", { count: paginatedPreview?.page_count ?? 0 })}
        width="44rem"
        testid="doc-paginated-preview"
        closeLabel={tf("docs.close_btn")}
      >
        {#snippet headerActions()}
          <a
            class="nk-button nk-button-primary"
            href={`/api/v1/docs/${encodeURIComponent(activeDoc!.doc_uid)}/export/pdf`}
            onclick={(e) => handlePdfExportClick(e)}
          >
            <Icon name="download" size={14} />
            <span>{tf("docs.export_pdf_btn")}</span>
          </a>
        {/snippet}
        {#if paginatedPreview}
          <div class="docs-pages-stack">
            {#each paginatedPreview.pages as pg (pg.page_no)}
              <div class="docs-preview-page" data-testid={`doc-preview-page-${pg.page_no}`}>
                <div class="docs-preview-page-no">#{pg.page_no}</div>
                {#each pg.lines as ln, li (li)}
                  <p class="docs-preview-line">{ln.text}</p>
                {/each}
              </div>
            {/each}
          </div>
        {/if}
      </SlideDrawer>
    </div>
  {/if}
</section>

<style>
  .docs-root {
    width: 100%;
    min-width: 0;
  }

  .docs-fullscreen {
    position: fixed;
    inset: 0;
    z-index: 90;
    background: var(--glass-page-bg, var(--nk-bg));
    color: var(--nk-text);
    overflow-y: auto;
    padding: 1rem 1.5rem 2.5rem;
  }

  /* ── Document List View (Sweeping Liquid Glass Panel) ──────────────────── */
  .docs-list-shell,
  .docs-list-shell.nk-spotlight {
    overflow: visible;
    max-width: 72rem;
    margin: 0 auto;
    padding: 1.25rem 1.5rem 1.65rem;
    display: flex;
    flex-direction: column;
    gap: 1rem;
  }

  @media (max-width: 720px) {
    .docs-list-shell {
      padding: 1rem 1rem 1.25rem;
    }
  }

  .docs-list-shell > .docs-list-topbar {
    position: relative;
    z-index: 25;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    flex-wrap: wrap;
    padding-bottom: 0.75rem;
    border-bottom: 1px solid var(--nk-hairline);
  }

  .docs-list-topbar-left {
    display: inline-flex;
    align-items: center;
    gap: 0.55rem;
  }

  .docs-heading {
    margin: 0;
    font-size: 1.25rem;
    font-weight: 650;
    color: var(--nk-text);
  }

  .docs-list-topbar-right {
    display: inline-flex;
    align-items: center;
    gap: 0.45rem;
    flex-wrap: wrap;
  }

  .docs-view-switch {
    display: inline-flex;
    align-items: center;
    gap: 0.1rem;
    padding: 0.16rem;
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
    border: 1px solid var(--nk-hairline);
  }

  .docs-filter-tabs {
    padding-bottom: 0.25rem;
  }

  .docs-create-form {
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .docs-pop-title {
    font-size: 0.88rem;
    font-weight: 600;
    color: var(--nk-text);
  }

  .docs-pop-actions {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 0.5rem;
  }

  .docs-inline-panel {
    margin-bottom: 0.25rem;
  }

  .docs-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(15.5rem, 1fr));
    gap: 1rem;
  }

  .doc-paper-card {
    font: inherit;
    display: flex;
    flex-direction: column;
    justify-content: space-between;
    gap: 0.7rem;
    min-height: 10.5rem;
    padding: 1.1rem 1.15rem 0.9rem;
    text-align: left;
    border: 1px solid var(--nk-hairline);
    border-radius: var(--nk-radius-lg);
    background: var(--nk-surface-subtle);
    color: var(--nk-text);
    box-shadow: inset 0 1px 0 var(--glass-rim-hairline, rgba(255, 255, 255, 0.1));
    cursor: pointer;
    transition:
      transform var(--glass-duration, 200ms) var(--ease-spring, ease),
      box-shadow var(--glass-duration, 200ms) var(--ease-spring, ease),
      background var(--glass-duration, 200ms) var(--ease-spring, ease),
      border-color var(--glass-duration, 200ms) var(--ease-spring, ease);
  }

  .doc-paper-card:hover {
    transform: translateY(-2px);
    background: var(--nk-surface-hover);
    box-shadow:
      0 10px 26px rgba(0, 0, 0, 0.14),
      inset 0 1px 0 var(--glass-rim-top, rgba(255, 255, 255, 0.28));
    border-color: color-mix(in srgb, var(--nk-accent) 48%, var(--nk-hairline));
  }

  .doc-card-head {
    display: flex;
    align-items: flex-start;
    gap: 0.48rem;
    min-width: 0;
  }

  .doc-card-icon {
    color: var(--nk-accent);
    margin-top: 0.12rem;
    flex-shrink: 0;
  }

  .doc-card-title {
    flex: 1 1 auto;
    min-width: 0;
    font-size: 0.96rem;
    font-weight: 620;
    line-height: 1.38;
    color: var(--nk-text);
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    word-break: break-word;
  }

  .doc-card-marks {
    display: inline-flex;
    align-items: center;
    gap: 0.28rem;
    color: var(--nk-accent);
    flex-shrink: 0;
    margin-top: 0.14rem;
  }

  .doc-card-excerpt {
    margin: 0;
    flex: 1 1 auto;
    font-size: 0.84rem;
    line-height: 1.55;
    color: var(--nk-text-muted);
    display: -webkit-box;
    -webkit-line-clamp: 3;
    line-clamp: 3;
    -webkit-box-orient: vertical;
    overflow: hidden;
    word-break: break-word;
  }

  .doc-card-foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    padding-top: 0.6rem;
    border-top: 1px solid var(--nk-hairline);
    font-size: 0.76rem;
    color: var(--nk-text-muted);
    font-family: var(--nk-font-mono);
  }

  .docs-list-sheet {
    list-style: none;
    margin: 0;
    padding: 0;
    border-top: 1px solid var(--nk-hairline);
  }

  .docs-list-row {
    border-bottom: 1px solid var(--nk-hairline);
  }

  .docs-list-row:last-child {
    border-bottom: none;
  }

  .docs-row-btn {
    font: inherit;
    width: 100%;
    display: flex;
    align-items: center;
    gap: 0.65rem;
    padding: 0.78rem 1rem;
    border: none;
    background: transparent;
    color: var(--nk-text);
    text-align: left;
    cursor: pointer;
    transition: background 120ms ease;
  }

  .docs-row-btn:hover {
    background: var(--nk-surface-subtle);
  }

  .docs-row-title {
    font-size: 0.92rem;
    font-weight: 560;
    color: var(--nk-text);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    max-width: 24rem;
  }

  .docs-row-mark {
    color: var(--nk-text-muted);
    display: inline-flex;
    flex-shrink: 0;
  }

  .docs-row-mark.is-star {
    color: var(--nk-accent);
  }

  .docs-row-excerpt {
    flex: 1 1 auto;
    min-width: 0;
    font-size: 0.83rem;
    color: var(--nk-text-muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .docs-row-meta {
    flex-shrink: 0;
    font-size: 0.78rem;
    color: var(--nk-text-muted);
    font-family: var(--nk-font-mono);
  }

  .docs-drawer-form {
    display: flex;
    gap: 0.5rem;
    align-items: center;
    margin-bottom: 1rem;
  }

  .docs-drawer-form .nk-input {
    flex: 1 1 auto;
    min-width: 0;
  }

  .docs-drawer-folders {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.4rem;
  }

  .docs-drawer-folder-item {
    display: flex;
    align-items: center;
    gap: 0.55rem;
    padding: 0.55rem 0.75rem;
    border-radius: var(--nk-radius);
    border: 1px solid var(--nk-hairline);
    background: var(--nk-surface-subtle);
    font-size: 0.88rem;
  }

  .docs-import-stack {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }

  .docs-import-textarea {
    font-family: var(--nk-font-mono);
    font-size: 0.84rem;
    resize: vertical;
  }

  .docs-preview-card {
    padding: 0.85rem;
    border-radius: var(--nk-radius);
    border: 1px solid var(--nk-hairline);
    background: var(--nk-surface-subtle);
    font-size: 0.84rem;
  }

  .docs-preview-card ul {
    margin: 0.45rem 0 0;
    padding-left: 1.2rem;
  }

  /* ── Document Editor View ───────────────────────────────────────────────── */
  .doc-editor-shell {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
    min-width: 0;
  }

  .doc-editor-topbar {
    position: relative;
    z-index: 20;
    overflow: visible;
    max-width: 72rem;
    width: 100%;
    margin: 0 auto;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.65rem;
    flex-wrap: wrap;
    padding: 0.48rem 0.85rem;
    border-radius: var(--nk-radius-lg);
  }

  .doc-topbar-left,
  .doc-topbar-right {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    flex-wrap: wrap;
  }

  .doc-back-btn {
    padding: 0.32rem 0.55rem;
    color: var(--nk-text);
  }

  .doc-topbar-divider {
    width: 1px;
    height: 1rem;
    background: var(--nk-hairline);
  }

  .doc-save-pill {
    display: inline-flex;
    align-items: center;
    gap: 0.38rem;
    font-size: 0.8rem;
    color: var(--nk-text-muted);
    padding: 0 0.35rem;
  }

  .doc-save-dot {
    width: 7px;
    height: 7px;
    border-radius: 9999px;
    background: var(--nk-accent);
  }

  .doc-save-pill.is-dirty .doc-save-dot {
    background: var(--nk-warning);
  }

  .doc-save-pill.is-failed .doc-save-dot {
    background: var(--nk-danger);
  }

  .doc-save-pill.is-saving .doc-save-dot {
    opacity: 0.55;
  }

  .doc-ver-pill {
    font: inherit;
    font-family: var(--nk-font-mono);
    font-size: 0.76rem;
    padding: 0.16rem 0.55rem;
    color: var(--nk-text-muted);
    cursor: pointer;
    transition: background 140ms ease, color 140ms ease, border-color 140ms ease;
  }

  .doc-ver-pill:hover {
    color: var(--nk-text);
    border-color: color-mix(in srgb, var(--nk-accent) 45%, var(--glass-border));
  }

  .doc-save-cta {
    padding: 0.32rem 0.75rem;
    font-size: 0.84rem;
  }

  .doc-collab-btn {
    padding: 0.32rem 0.58rem;
    font-size: 0.84rem;
  }

  @media (max-width: 640px) {
    .doc-collab-label {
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
  }

  .doc-menu-section {
    display: flex;
    flex-direction: column;
    gap: 0.12rem;
    margin-bottom: 0.35rem;
  }

  .doc-menu-section-label {
    font-size: 0.72rem;
    font-weight: 600;
    color: var(--nk-text-muted);
    padding: 0.15rem 0.35rem 0.25rem;
  }

  .doc-menu-link {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    padding: 0.4rem 0.45rem;
    border-radius: var(--nk-radius-sm);
    color: var(--nk-text);
    text-decoration: none;
    font-size: 0.84rem;
    transition: background 120ms ease;
  }

  .doc-menu-link:hover {
    background: var(--nk-surface-hover);
  }

  .doc-menu-lock-meta {
    display: flex;
    align-items: center;
    gap: 0.4rem;
    padding: 0.4rem 0.45rem 0.1rem;
    border-top: 1px solid var(--nk-hairline);
    font-size: 0.75rem;
    color: var(--nk-text-muted);
  }

  .doc-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    flex-wrap: wrap;
    margin-bottom: 0;
  }

  .doc-takeover-input {
    width: auto;
    min-width: 14rem;
  }

  .doc-banner-desc {
    margin: 0.3rem 0 0;
    font-size: 0.84rem;
  }

  .doc-banner-list {
    margin: 0.3rem 0 0;
    padding-left: 1.15rem;
    font-size: 0.82rem;
  }

  .nk-doc-freshness-banner {
    padding: 0.7rem 0.9rem;
    border-radius: var(--nk-radius);
    background: var(--nk-warning-bg);
    color: var(--nk-warning);
    border: 1px solid var(--nk-warning-border);
  }

  .nk-doc-inferences-box {
    padding: 0.65rem 0.85rem;
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
    color: var(--nk-text);
    border: 1px solid var(--nk-hairline);
  }

  /* ── Borderless Title inside Paper Sheet ────────────────────────────────── */
  .doc-sheet-title-wrap {
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
    padding-bottom: 0.9rem;
    border-bottom: 1px solid var(--nk-hairline);
  }

  .doc-sheet-flags {
    display: flex;
    align-items: center;
    gap: 0.35rem;
  }

  .doc-sheet-title {
    font: inherit;
    width: 100%;
    border: none;
    background: transparent;
    color: var(--nk-text);
    font-size: 1.85rem;
    font-weight: 700;
    letter-spacing: -0.025em;
    line-height: 1.28;
    padding: 0.15rem 0;
  }

  .doc-sheet-title:focus {
    outline: none;
  }

  .doc-sheet-title:focus-visible {
    outline: none;
    box-shadow: 0 2px 0 0 var(--nk-accent);
  }

  .doc-sheet-title::placeholder {
    color: var(--nk-text-muted);
    opacity: 0.55;
  }

  .doc-sheet-title:disabled {
    cursor: default;
  }

  .doc-sheet-footer-bar {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.4rem;
  }

  .doc-footer-pill {
    font: inherit;
    font-size: 0.8rem;
    padding: 0.3rem 0.72rem;
    color: var(--nk-text-muted);
    cursor: pointer;
    transition: background 140ms ease, color 140ms ease, border-color 140ms ease;
  }

  .doc-footer-pill:hover {
    color: var(--nk-text);
    border-color: color-mix(in srgb, var(--nk-accent) 45%, var(--glass-border));
  }

  /* ── Export & Page Preview Drawers ─────────────────────────────────────── */
  .docs-export-pre {
    margin: 0;
    padding: 1rem;
    border-radius: var(--nk-radius);
    border: 1px solid var(--nk-hairline);
    background: var(--nk-surface-subtle);
    color: var(--nk-text);
    font-family: var(--nk-font-mono);
    font-size: 0.83rem;
    line-height: 1.6;
    white-space: pre-wrap;
    word-break: break-word;
  }

  .docs-pages-stack {
    display: flex;
    flex-direction: column;
    gap: 1rem;
  }

  .docs-preview-page {
    padding: 1.5rem 1.75rem;
    border-radius: var(--nk-radius);
    border: 1px solid var(--nk-hairline);
    background: var(--nk-surface-subtle);
  }

  .docs-preview-page-no {
    font-size: 0.74rem;
    font-family: var(--nk-font-mono);
    color: var(--nk-text-muted);
    margin-bottom: 0.65rem;
    padding-bottom: 0.35rem;
    border-bottom: 1px solid var(--nk-hairline);
  }

  .docs-preview-line {
    margin: 0.2rem 0;
    font-size: 0.9rem;
    line-height: 1.6;
    color: var(--nk-text);
  }
</style>

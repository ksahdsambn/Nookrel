<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, getCsrfToken } from "../api/client";
  import CommentThread from "../ui/CommentThread.svelte";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface FolderRecord {
    folder_uid: string;
    parent_folder_uid: string | null;
    name: string;
  }

  interface FileEntry {
    file_uid: string;
    folder_uid: string | null;
    name: string;
    current_version: number;
    current_version_uid: string;
    detected_mime: string;
    size_bytes: number;
    storage_status: string;
    parse_status: string;
    parse_error_reason: string;
    reference_count: number;
  }

  interface FileVersionItem {
    version_uid: string;
    version_no: number;
    original_name: string;
    size_bytes: number;
    blake3_hex: string;
    parse_status: string;
    download_path: string;
  }

  interface DeleteImpact {
    file_uid: string;
    name: string;
    version_count: number;
    reference_count: number;
    comment_count: number;
  }

  let {
    t,
    projectUid,
    initialFileUid = null,
    canWrite = true,
  }: {
    t: Translator;
    projectUid: string;
    initialFileUid?: string | null;
    canWrite?: boolean;
  } = $props();

  let currentFolderUid = $state<string | null>(null);
  let folders = $state<FolderRecord[]>([]);
  let files = $state<FileEntry[]>([]);
  let allRootFolders = $state<FolderRecord[]>([]);
  let newFolderName = $state("");
  let uploadProgress = $state<number | null>(null);
  let activeUploadSession = $state<string | null>(null);
  let uploadCancelled = $state(false);
  let errMsg = $state<string | null>(null);

  interface ArchiveEntryMeta {
    name: string;
    compressed_size: number;
    uncompressed_size: number;
    source_anchor: string;
  }

  interface FilePreviewPayload {
    file_uid: string;
    version_uid: string;
    name: string;
    detected_mime: string;
    parse_status: string;
    parse_error_reason: string;
    preview_kind: string;
    page: number;
    total_pages: number;
    text: string | null;
    scanned_no_text: boolean;
    exif_orientation: number | null;
    rotation_degrees: number;
    thumbnail_path: string | null;
    archive_entries: ArchiveEntryMeta[];
    source_anchor: string;
  }

  let selectedFile = $state<FileEntry | null>(null);
  let versions = $state<FileVersionItem[]>([]);
  let preview = $state<FilePreviewPayload | null>(null);
  let previewZoom = $state<number>(1);
  let lastAutoSelectedFileUid = $state<string | null>(null);
  let moveTarget = $state<string>("");
  let deleteImpact = $state<DeleteImpact | null>(null);

  interface ExchangePolicy {
    file_uid: string;
    original_access: string;
    preview_access: string;
    unsanitized_copy_access: string;
    handling_mode: string;
    sharing_suspended: boolean;
  }

  interface FileDerivation {
    derivation_uid: string;
    derivation_kind: string;
    target_uid: string;
    source_sha256: string;
    copy_access: string;
  }

  interface ImportSessionItem {
    session_uid: string;
    source_format: string;
    target_mode: string;
    target_table_name: string | null;
    status: string;
  }

  interface InferredColumnItem {
    col_index: number;
    col_letter: string;
    header_name: string;
    inferred_type: string;
    detected_currency: string | null;
  }

  interface InspectedRegionItem {
    sheet_name: string;
    range: string;
    header_row_1based: number;
    target_table_name: string;
    columns: InferredColumnItem[];
    total_data_rows: number;
    unverified_formulas: Array<{ sheet_name: string; cell_ref: string; formula: string }>;
  }

  interface ImportInspectionReport {
    source_format: string;
    date_system: string;
    regions: InspectedRegionItem[];
    unverified_formulas: Array<{ sheet_name: string; cell_ref: string; formula: string }>;
    default_conversion_blocked: boolean;
    warnings: string[];
  }

  interface ImportChangePlanSummary {
    read_count: number;
    create_count: number;
    update_count: number;
    skip_count: number;
    conflict_count: number;
    error_count: number;
  }

  interface ImportChangePlanPayload {
    plan_hash: string;
    import_mode: string;
    total_summary: ImportChangePlanSummary;
  }

  let exchangePolicy = $state<ExchangePolicy | null>(null);
  let exchangeDerivations = $state<FileDerivation[]>([]);
  let exchangeStatusMsg = $state<string | null>(null);
  let lastOpenedWorkbookUid = $state<string | null>(null);
  let importTargetName = $state<string>("");
  let activeImportSession = $state<ImportSessionItem | null>(null);
  let importInspection = $state<ImportInspectionReport | null>(null);
  let unverifiedFormulaPolicy = $state<string>("block");
  interface ImportExecutionReportPayload {
    batch_uid: string;
    request_locale: string;
    report_title: string;
    summary_text: string;
    created_count: number;
    updated_count: number;
    skipped_count: number;
    failed_count: number;
  }

  let importMode = $state<string>("create_new");
  let dupPolicy = $state<string>("skip");
  let blankPolicy = $state<string>("keep_existing");
  let importPlan = $state<ImportChangePlanPayload | null>(null);
  let allowPartialValid = $state<boolean>(false);
  let importReport = $state<ImportExecutionReportPayload | null>(null);
  let rollbackMsg = $state<string | null>(null);

  interface AiFileAnalysisRecord {
    analysis_uid: string;
    project_uid: string;
    source_file_uid: string;
    source_version_uid: string;
    analysis_kind: string;
    ocr_authorized: boolean;
    vision_model_uid: string | null;
    status: string;
    extracted_text: string;
    unread_pages: number[];
    unparsed_reason: string;
    sharing_suspended: boolean;
    suspended_reason: string;
    created_at_ms: number;
  }

  let aiAnalyses = $state<AiFileAnalysisRecord[]>([]);
  let latestAiAnalysis = $state<AiFileAnalysisRecord | null>(null);
  let aiOcrAuthorized = $state<boolean>(false);
  let aiPrompt = $state<string>("");
  let aiBusy = $state<boolean>(false);
  let aiErrMsg = $state<string | null>(null);

  async function loadEntries(folderUid: string | null = currentFolderUid): Promise<void> {
    errMsg = null;
    try {
      const q = folderUid ? `?folder_uid=${encodeURIComponent(folderUid)}` : "";
      const res = await apiRequest<{ folders: FolderRecord[]; files: FileEntry[] }>(
        `/api/v1/projects/${projectUid}/files${q}`,
      );
      folders = res.folders;
      files = res.files;
      if (!folderUid) {
        allRootFolders = res.folders;
      }
      if (
        initialFileUid &&
        initialFileUid !== lastAutoSelectedFileUid &&
        res.files.some((item) => item.file_uid === initialFileUid)
      ) {
        const target = res.files.find((item) => item.file_uid === initialFileUid);
        if (target) {
          lastAutoSelectedFileUid = initialFileUid;
          void selectFile(target);
        }
      }
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function createFolder(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    const name = newFolderName.trim();
    if (!name) return;
    try {
      await apiRequest(`/api/v1/projects/${projectUid}/folders`, {
        method: "POST",
        csrf: true,
        body: { name, parent_folder_uid: currentFolderUid },
      });
      newFolderName = "";
      await loadEntries();
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function cancelActiveUpload(): Promise<void> {
    uploadCancelled = true;
    const suid = activeUploadSession;
    activeUploadSession = null;
    uploadProgress = null;
    if (suid) {
      try {
        await apiRequest(`/api/v1/projects/${projectUid}/uploads/${suid}/cancel`, {
          method: "POST",
          csrf: true,
        });
      } catch {
        // best-effort cancel
      }
    }
  }

  async function uploadFiles(fileList: FileList | null): Promise<void> {
    if (!fileList || fileList.length === 0) return;
    errMsg = null;
    uploadCancelled = false;
    const chunkSize = 256 * 1024;
    try {
      for (let i = 0; i < fileList.length; i++) {
        if (uploadCancelled) break;
        const f = fileList[i];
        if (!f) continue;
        uploadProgress = 0;
        const sess = await apiRequest<{ session_uid: string; total_chunks: number }>(
          `/api/v1/projects/${projectUid}/uploads`,
          {
            method: "POST",
            csrf: true,
            body: {
              file_name: f.name,
              declared_mime: f.type || "application/octet-stream",
              folder_uid: currentFolderUid,
              total_size_bytes: f.size,
              chunk_size_bytes: chunkSize,
            },
          },
        );
        activeUploadSession = sess.session_uid;
        const csrf = getCsrfToken() ?? "";
        for (let idx = 0; idx < sess.total_chunks; idx++) {
          if (uploadCancelled) break;
          const slice = f.slice(idx * chunkSize, (idx + 1) * chunkSize);
          const buf = await slice.arrayBuffer();
          const resp = await fetch(
            `/api/v1/projects/${projectUid}/uploads/${sess.session_uid}/chunks/${idx}`,
            {
              method: "PUT",
              credentials: "same-origin",
              headers: {
                "Content-Type": "application/octet-stream",
                "X-CSRF-Token": csrf,
              },
              body: buf,
            },
          );
          if (!resp.ok) throw new Error(`chunk ${idx} failed (${resp.status})`);
          uploadProgress = Math.round(((idx + 1) / sess.total_chunks) * 100);
        }
        if (!uploadCancelled) {
          await apiRequest(
            `/api/v1/projects/${projectUid}/uploads/${sess.session_uid}/complete`,
            { method: "POST", csrf: true },
          );
        }
        activeUploadSession = null;
      }
      uploadProgress = null;
      await loadEntries();
    } catch (e) {
      activeUploadSession = null;
      uploadProgress = null;
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function loadPreview(fileUid: string, page = 1): Promise<void> {
    try {
      preview = await apiRequest<FilePreviewPayload>(
        `/api/v1/projects/${projectUid}/files/${fileUid}/preview?page=${page}`,
      );
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function loadExchangePolicy(fileUid: string): Promise<void> {
    try {
      const res = await apiRequest<{
        policy: ExchangePolicy | null;
        derivations: FileDerivation[];
      }>(`/api/v1/projects/${projectUid}/files/${fileUid}/exchange-policy`);
      exchangePolicy = res.policy;
      exchangeDerivations = res.derivations;
    } catch {
      exchangePolicy = null;
      exchangeDerivations = [];
    }
  }

  async function loadFileAiAnalyses(fileUid: string): Promise<void> {
    try {
      const res = await apiRequest<{ analyses: AiFileAnalysisRecord[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/files/${encodeURIComponent(fileUid)}/ai-analyses`,
      );
      aiAnalyses = res.analyses ?? [];
      if (!latestAiAnalysis || latestAiAnalysis.source_file_uid !== fileUid) {
        latestAiAnalysis = aiAnalyses[0] ?? null;
      }
    } catch {
      aiAnalyses = [];
    }
  }

  async function handleAnalyzeFileWithAi(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!selectedFile || aiBusy) return;
    aiBusy = true;
    aiErrMsg = null;
    try {
      const res = await apiRequest<{ analysis: AiFileAnalysisRecord }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/files/${encodeURIComponent(selectedFile.file_uid)}/ai-analyze`,
        {
          method: "POST",
          csrf: true,
          body: {
            ocr_authorized: aiOcrAuthorized,
            prompt: aiPrompt.trim() || null,
          },
        },
      );
      latestAiAnalysis = res.analysis;
      await loadFileAiAnalyses(selectedFile.file_uid);
    } catch (e) {
      aiErrMsg = e instanceof Error ? e.message : String(e);
    } finally {
      aiBusy = false;
    }
  }

  async function selectFile(f: FileEntry): Promise<void> {
    selectedFile = f;
    deleteImpact = null;
    preview = null;
    previewZoom = 1;
    exchangeStatusMsg = null;
    lastOpenedWorkbookUid = null;
    activeImportSession = null;
    importInspection = null;
    importPlan = null;
    importReport = null;
    rollbackMsg = null;
    allowPartialValid = false;
    aiAnalyses = [];
    latestAiAnalysis = null;
    aiOcrAuthorized = false;
    aiPrompt = "";
    aiErrMsg = null;
    importTargetName = f.name.replace(/\.[^.]+$/, "");
    moveTarget = f.folder_uid ?? "";
    try {
      const res = await apiRequest<{ versions: FileVersionItem[] }>(
        `/api/v1/projects/${projectUid}/files/${f.file_uid}/versions`,
      );
      versions = res.versions;
      await loadPreview(f.file_uid, 1);
      await loadExchangePolicy(f.file_uid);
      await loadFileAiAnalyses(f.file_uid);
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function handleArchiveOnly(): Promise<void> {
    if (!selectedFile) return;
    errMsg = null;
    try {
      const res = await apiRequest<{ policy: ExchangePolicy; derivation: FileDerivation }>(
        `/api/v1/projects/${projectUid}/files/${selectedFile.file_uid}/archive-only`,
        { method: "POST", csrf: true, body: {} },
      );
      exchangePolicy = res.policy;
      exchangeStatusMsg = t("file.exchange.status_archived");
      await loadExchangePolicy(selectedFile.file_uid);
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function handleOpenWorkbook(): Promise<void> {
    if (!selectedFile) return;
    errMsg = null;
    try {
      const res = await apiRequest<{
        workbook: { workbook_uid: string };
        policy: ExchangePolicy;
      }>(`/api/v1/projects/${projectUid}/files/${selectedFile.file_uid}/open-workbook`, {
        method: "POST",
        csrf: true,
        body: {},
      });
      exchangePolicy = res.policy;
      lastOpenedWorkbookUid = res.workbook.workbook_uid;
      exchangeStatusMsg = t("file.exchange.status_workbook_opened");
      await loadExchangePolicy(selectedFile.file_uid);
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function handleCreateImportSession(): Promise<void> {
    if (!selectedFile) return;
    errMsg = null;
    const isXlsx = selectedFile.name.toLowerCase().endsWith(".xlsx");
    try {
      const sess = await apiRequest<ImportSessionItem>(
        `/api/v1/projects/${projectUid}/import-sessions`,
        {
          method: "POST",
          csrf: true,
          body: {
            source_kind: "file",
            source_file_uid: selectedFile.file_uid,
            source_format: isXlsx ? "xlsx" : "csv",
            target_mode: "new_table",
            target_table_name: importTargetName.trim() || selectedFile.name,
          },
        },
      );
      activeImportSession = sess;
      importInspection = null;
      unverifiedFormulaPolicy = "block";
      exchangeStatusMsg = t("file.exchange.status_session_draft");
      await loadExchangePolicy(selectedFile.file_uid);
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function handleInspectImportSession(): Promise<void> {
    if (!activeImportSession) return;
    errMsg = null;
    try {
      importInspection = await apiRequest<ImportInspectionReport>(
        `/api/v1/projects/${projectUid}/import-sessions/${activeImportSession.session_uid}/inspect`,
        { method: "POST", csrf: true, body: {} },
      );
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function handleSaveImportMapping(): Promise<void> {
    if (!activeImportSession || !importInspection) return;
    errMsg = null;
    try {
      const res = await apiRequest<{ session: ImportSessionItem }>(
        `/api/v1/projects/${projectUid}/import-sessions/${activeImportSession.session_uid}/mapping`,
        {
          method: "PUT",
          csrf: true,
          body: {
            unverified_formula_policy: unverifiedFormulaPolicy === "block" ? null : unverifiedFormulaPolicy,
            regions: importInspection.regions.map((r) => ({
              sheet_name: r.sheet_name,
              range: r.range,
              header_row_1based: r.header_row_1based,
              target_table_name: r.target_table_name,
              unique_key_columns: r.columns[0] ? [r.columns[0].header_name] : [],
              columns: r.columns.map((c) => ({
                source_col_index: c.col_index,
                source_header: c.header_name,
                target_field_name: c.header_name,
                target_field_type: c.inferred_type,
                currency_code: c.detected_currency,
              })),
            })),
          },
        },
      );
      activeImportSession = res.session;
      importPlan = null;
      exchangeStatusMsg = t("file.exchange.mapping_saved");
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function handleGenerateImportPlan(): Promise<void> {
    if (!activeImportSession) return;
    errMsg = null;
    try {
      const res = await apiRequest<{
        session: ImportSessionItem;
        plan: ImportChangePlanPayload;
      }>(
        `/api/v1/projects/${projectUid}/import-sessions/${activeImportSession.session_uid}/plan`,
        {
          method: "POST",
          csrf: true,
          body: {
            import_mode: importMode,
            duplicate_in_source_policy: dupPolicy,
            blank_policy: blankPolicy,
            clear_token: "__CLEAR__",
          },
        },
      );
      activeImportSession = res.session;
      importPlan = res.plan;
      importReport = null;
      rollbackMsg = null;
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function handlePublishImport(): Promise<void> {
    if (!activeImportSession) return;
    errMsg = null;
    try {
      const locale = document.documentElement.lang === "en" ? "en" : "zh-CN";
      const res = await apiRequest<{
        session: ImportSessionItem;
        report: ImportExecutionReportPayload;
      }>(
        `/api/v1/projects/${projectUid}/import-sessions/${activeImportSession.session_uid}/publish`,
        {
          method: "POST",
          csrf: true,
          body: { allow_partial_valid: allowPartialValid, locale },
        },
      );
      activeImportSession = res.session;
      importReport = res.report;
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function handleRollbackImport(): Promise<void> {
    if (!activeImportSession) return;
    errMsg = null;
    try {
      const res = await apiRequest<{ summary_text: string }>(
        `/api/v1/projects/${projectUid}/import-sessions/${activeImportSession.session_uid}/rollback`,
        { method: "POST", csrf: true, body: {} },
      );
      rollbackMsg = res.summary_text || t("file.exchange.rollback_done");
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function handleCancelImportSession(): Promise<void> {
    if (!activeImportSession) return;
    errMsg = null;
    try {
      const sess = await apiRequest<ImportSessionItem>(
        `/api/v1/projects/${projectUid}/import-sessions/${activeImportSession.session_uid}/cancel`,
        { method: "POST", csrf: true, body: {} },
      );
      activeImportSession = sess;
      exchangeStatusMsg = t("file.exchange.status_session_cancelled");
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function moveSelectedFile(): Promise<void> {
    if (!selectedFile) return;
    try {
      await apiRequest(`/api/v1/projects/${projectUid}/files/${selectedFile.file_uid}/move`, {
        method: "POST",
        csrf: true,
        body: { target_folder_uid: moveTarget || null },
      });
      await loadEntries();
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function previewDeleteImpact(): Promise<void> {
    if (!selectedFile) return;
    try {
      deleteImpact = await apiRequest<DeleteImpact>(
        `/api/v1/projects/${projectUid}/files/${selectedFile.file_uid}/delete-impact`,
      );
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function confirmSoftDelete(): Promise<void> {
    if (!selectedFile) return;
    try {
      await apiRequest(`/api/v1/projects/${projectUid}/files/${selectedFile.file_uid}/delete`, {
        method: "POST",
        csrf: true,
      });
      selectedFile = null;
      deleteImpact = null;
      await loadEntries();
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  onMount(() => {
    void loadEntries(null);
  });
</script>

<div class="nk-card" data-testid="file-center-view">
  <h2>{t("project.nav.files")}</h2>

  {#if errMsg}
    <div class="nk-alert-error" role="alert">{errMsg}</div>
  {/if}

  {#if canWrite}
    <div
      class="nk-row"
      style="gap: 0.75rem; flex-wrap: wrap; margin-bottom: 1rem; padding: 0.75rem; border: 1px dashed var(--nk-border, #cbd5e1); border-radius: 6px;"
      role="region"
      aria-label={t("file.action.upload")}
      data-testid="file-dropzone"
      ondragover={(e) => e.preventDefault()}
      ondrop={(e) => {
        e.preventDefault();
        void uploadFiles(e.dataTransfer?.files ?? null);
      }}
    >
      <label class="nk-button nk-button-primary" for="nk-file-upload-input">
        {t("file.action.upload")}
        <input
          id="nk-file-upload-input"
          type="file"
          multiple
          class="nk-sr-only"
          data-testid="file-upload-input"
          onchange={(e) => void uploadFiles((e.currentTarget as HTMLInputElement).files)}
        />
      </label>
      {#if uploadProgress !== null}
        <span class="nk-muted" data-testid="file-upload-progress">{uploadProgress}%</span>
        <button
          type="button"
          class="nk-button"
          data-testid="file-upload-cancel"
          onclick={() => void cancelActiveUpload()}
        >
          {t("task.action.cancel")}
        </button>
      {/if}

      <form onsubmit={(e) => void createFolder(e)} class="nk-row" style="gap: 0.5rem;">
        <label class="nk-sr-only" for="nk-new-folder">{t("file.folder.new")}</label>
        <input
          id="nk-new-folder"
          class="nk-input"
          type="text"
          style="width: 12rem;"
          data-testid="new-folder-input"
          bind:value={newFolderName}
        />
        <button type="submit" class="nk-button" data-testid="new-folder-btn">
          {t("file.folder.new")}
        </button>
      </form>
    </div>
  {/if}

  {#if currentFolderUid}
    <button
      type="button"
      class="nk-button"
      style="margin-bottom: 0.75rem;"
      data-testid="folder-back-root"
      onclick={() => {
        currentFolderUid = null;
        void loadEntries(null);
      }}
    >
      {t("app.nav.back")}
    </button>
  {/if}

  {#if folders.length > 0}
    <ul class="nk-list" data-testid="folders-list" style="margin-bottom: 0.75rem;">
      {#each folders as fld (fld.folder_uid)}
        <li class="nk-list-item">
          <button
            type="button"
            class="nk-button"
            data-testid={`open-folder-${fld.folder_uid}`}
            onclick={() => {
              currentFolderUid = fld.folder_uid;
              void loadEntries(fld.folder_uid);
            }}
          >
            {fld.name}
          </button>
        </li>
      {/each}
    </ul>
  {/if}

  <ul class="nk-list" data-testid="files-list">
    {#each files as f (f.file_uid)}
      <li class="nk-list-item" data-testid={`file-row-${f.file_uid}`}>
        <div>
          <button
            type="button"
            class="nk-button"
            data-testid={`select-file-${f.file_uid}`}
            onclick={() => void selectFile(f)}
          >
            {f.name}
          </button>
          <span class="nk-muted">
            · v{f.current_version} · {f.size_bytes} B · {f.parse_status}
          </span>
        </div>
        <a
          class="nk-button"
          href={`/api/v1/projects/${projectUid}/files/${f.file_uid}/download`}
          data-testid={`download-file-${f.file_uid}`}
        >
          {t("file.action.download")}
        </a>
      </li>
    {/each}
  </ul>

  {#if selectedFile}
    <div class="nk-card" style="margin-top: 1rem;" data-testid="file-detail-panel">
      <h3>{selectedFile.name} (v{selectedFile.current_version})</h3>

      {#if canWrite}
        <div class="nk-row" style="gap: 0.5rem; margin-bottom: 0.75rem; flex-wrap: wrap;">
          <label class="nk-sr-only" for="nk-move-folder">{t("file.action.move")}</label>
          <select
            id="nk-move-folder"
            class="nk-input"
            style="width: auto;"
            data-testid="move-folder-select"
            bind:value={moveTarget}
          >
            <option value="">/</option>
            {#each allRootFolders as fld (fld.folder_uid)}
              <option value={fld.folder_uid}>{fld.name}</option>
            {/each}
          </select>
          <button
            type="button"
            class="nk-button"
            data-testid="move-file-btn"
            onclick={() => void moveSelectedFile()}
          >
            {t("file.action.move")}
          </button>
          <button
            type="button"
            class="nk-button nk-button-danger"
            data-testid="file-delete-impact-btn"
            onclick={() => void previewDeleteImpact()}
          >
            {t("project.delete.btn")}
          </button>
        </div>
      {/if}

      {#if canWrite}
        <div class="nk-card" style="margin-bottom: 0.75rem;" data-testid="file-exchange-panel">
          <h4 style="margin-top: 0;">{t("file.exchange.title")}</h4>
          <div class="nk-row" style="gap: 0.5rem; flex-wrap: wrap; margin-bottom: 0.5rem;">
            <button
              type="button"
              class="nk-button"
              data-testid="exchange-archive-only-btn"
              onclick={() => void handleArchiveOnly()}
            >
              {t("file.exchange.archive_only")}
            </button>
            {#if selectedFile.name.toLowerCase().endsWith(".xlsx")}
              <button
                type="button"
                class="nk-button"
                data-testid="exchange-open-workbook-btn"
                onclick={() => void handleOpenWorkbook()}
              >
                {t("file.exchange.open_workbook")}
              </button>
            {/if}
          </div>
          <div class="nk-row" style="gap: 0.5rem; flex-wrap: wrap; margin-bottom: 0.5rem;">
            <label class="nk-sr-only" for="nk-import-target-name">
              {t("file.exchange.target_name_placeholder")}
            </label>
            <input
              id="nk-import-target-name"
              class="nk-input"
              style="width: auto;"
              placeholder={t("file.exchange.target_name_placeholder")}
              data-testid="exchange-import-target-input"
              bind:value={importTargetName}
            />
            <button
              type="button"
              class="nk-button"
              data-testid="exchange-create-import-session-btn"
              onclick={() => void handleCreateImportSession()}
            >
              {t("file.exchange.create_session")}
            </button>
            {#if activeImportSession && activeImportSession.status !== "cancelled"}
              <button
                type="button"
                class="nk-button"
                data-testid="exchange-inspect-import-btn"
                onclick={() => void handleInspectImportSession()}
              >
                {t("file.exchange.inspect_btn")}
              </button>
              <button
                type="button"
                class="nk-button nk-button-danger"
                data-testid="exchange-cancel-import-session-btn"
                onclick={() => void handleCancelImportSession()}
              >
                {t("file.exchange.cancel_session")}
              </button>
            {/if}
          </div>
          {#if importInspection}
            <div class="nk-card" style="margin-bottom: 0.5rem;" data-testid="exchange-inspection-panel">
              <p class="nk-muted" data-testid="exchange-inspection-meta">
                {importInspection.source_format} · {importInspection.date_system} ·
                {importInspection.regions.length}
              </p>
              {#if importInspection.warnings.length > 0}
                <div class="nk-muted" data-testid="exchange-inspection-warnings">
                  <strong>{t("file.exchange.hidden_merge_notice")}:</strong>
                  {importInspection.warnings.join(" | ")}
                </div>
              {/if}
              {#if importInspection.default_conversion_blocked}
                <div class="nk-alert-error" role="alert" data-testid="exchange-unverified-formula-alert">
                  {t("file.exchange.unverified_formula_warning")} ({importInspection.unverified_formulas.length})
                </div>
                <div class="nk-row" style="gap: 0.5rem; margin-top: 0.5rem;">
                  <label for="nk-formula-policy">{t("file.exchange.formula_policy_label")}</label>
                  <select
                    id="nk-formula-policy"
                    class="nk-input"
                    style="width: auto;"
                    data-testid="exchange-formula-policy-select"
                    bind:value={unverifiedFormulaPolicy}
                  >
                    <option value="block">{t("file.exchange.formula_policy_block")}</option>
                    <option value="skip_row">{t("file.exchange.formula_policy_skip_row")}</option>
                    <option value="use_cached">{t("file.exchange.formula_policy_use_cached")}</option>
                    <option value="keep_empty">{t("file.exchange.formula_policy_keep_empty")}</option>
                  </select>
                </div>
              {/if}
              {#each importInspection.regions as reg (`${reg.sheet_name}:${reg.range}`)}
                <div style="margin-top: 0.5rem;" data-testid={`exchange-region-${reg.sheet_name}`}>
                  <strong>{reg.sheet_name} ({reg.range})</strong>
                  <ul class="nk-list">
                    {#each reg.columns as col (col.col_index)}
                      <li class="nk-list-item">
                        <span>{col.col_letter}: {col.header_name}</span>
                        <span class="nk-mono">{col.inferred_type}</span>
                      </li>
                    {/each}
                  </ul>
                </div>
              {/each}
              <button
                type="button"
                class="nk-button nk-button-primary"
                style="margin-top: 0.5rem;"
                data-testid="exchange-save-mapping-btn"
                onclick={() => void handleSaveImportMapping()}
              >
                {t("file.exchange.save_mapping_btn")}
              </button>
              {#if activeImportSession && (activeImportSession.status === "configured" || activeImportSession.status === "planned")}
                <div class="nk-row" style="gap: 0.5rem; flex-wrap: wrap; margin-top: 0.75rem;">
                  <label for="nk-import-mode">{t("file.exchange.import_mode_label")}</label>
                  <select
                    id="nk-import-mode"
                    class="nk-input"
                    style="width: auto;"
                    data-testid="exchange-import-mode-select"
                    bind:value={importMode}
                  >
                    <option value="create_new">{t("file.exchange.mode_create_new")}</option>
                    <option value="append">{t("file.exchange.mode_append")}</option>
                    <option value="update_by_key">{t("file.exchange.mode_update_by_key")}</option>
                    <option value="merge_by_key">{t("file.exchange.mode_merge_by_key")}</option>
                    <option value="skip_existing">{t("file.exchange.mode_skip_existing")}</option>
                  </select>
                  <label for="nk-dup-policy">{t("file.exchange.dup_policy_label")}</label>
                  <select
                    id="nk-dup-policy"
                    class="nk-input"
                    style="width: auto;"
                    data-testid="exchange-dup-policy-select"
                    bind:value={dupPolicy}
                  >
                    <option value="skip">{t("file.exchange.dup_skip")}</option>
                    <option value="update">{t("file.exchange.dup_update")}</option>
                    <option value="hold_for_review">{t("file.exchange.dup_hold")}</option>
                  </select>
                  <label for="nk-blank-policy">{t("file.exchange.blank_policy_label")}</label>
                  <select
                    id="nk-blank-policy"
                    class="nk-input"
                    style="width: auto;"
                    data-testid="exchange-blank-policy-select"
                    bind:value={blankPolicy}
                  >
                    <option value="keep_existing">{t("file.exchange.blank_keep")}</option>
                    <option value="clear">{t("file.exchange.blank_clear")}</option>
                  </select>
                  <button
                    type="button"
                    class="nk-button"
                    data-testid="exchange-generate-plan-btn"
                    onclick={() => void handleGenerateImportPlan()}
                  >
                    {t("file.exchange.generate_plan_btn")}
                  </button>
                </div>
              {/if}
              {#if importPlan}
                <div class="nk-card" style="margin-top: 0.5rem;" data-testid="exchange-plan-preview">
                  <strong>{t("file.exchange.plan_summary_title")}</strong>
                  <p class="nk-mono" data-testid="exchange-plan-counts">
                    {t("file.exchange.plan_counts", {
                      read: importPlan.total_summary.read_count,
                      create: importPlan.total_summary.create_count,
                      update: importPlan.total_summary.update_count,
                      skip: importPlan.total_summary.skip_count,
                      conflict: importPlan.total_summary.conflict_count,
                      error: importPlan.total_summary.error_count,
                    })}
                  </p>
                  <p class="nk-mono" data-testid="exchange-plan-hash">{importPlan.plan_hash}</p>
                  <div class="nk-row" style="gap: 0.75rem; flex-wrap: wrap; margin-top: 0.5rem;">
                    <label class="nk-row" style="gap: 0.35rem;">
                      <input
                        type="checkbox"
                        data-testid="exchange-allow-partial-checkbox"
                        bind:checked={allowPartialValid}
                      />
                      <span>{t("file.exchange.allow_partial_label")}</span>
                    </label>
                    <button
                      type="button"
                      class="nk-button nk-button-primary"
                      data-testid="exchange-publish-btn"
                      onclick={() => void handlePublishImport()}
                    >
                      {t("file.exchange.publish_btn")}
                    </button>
                  </div>
                </div>
              {/if}
              {#if importReport && activeImportSession}
                <div class="nk-card" style="margin-top: 0.5rem;" data-testid="exchange-publish-report">
                  <strong data-testid="exchange-report-title">{importReport.report_title}</strong>
                  <p data-testid="exchange-report-summary">{importReport.summary_text}</p>
                  <div class="nk-row" style="gap: 0.5rem; flex-wrap: wrap;">
                    {#if importReport.failed_count > 0}
                      <a
                        class="nk-button"
                        href={`/api/v1/projects/${projectUid}/import-sessions/${activeImportSession.session_uid}/errors.csv`}
                        data-testid="exchange-download-errors-link"
                      >
                        {t("file.exchange.download_errors_btn")}
                      </a>
                    {/if}
                    <button
                      type="button"
                      class="nk-button nk-button-danger"
                      data-testid="exchange-rollback-btn"
                      onclick={() => void handleRollbackImport()}
                    >
                      {t("file.exchange.rollback_btn")}
                    </button>
                  </div>
                  {#if rollbackMsg}
                    <p class="nk-muted" data-testid="exchange-rollback-summary">{rollbackMsg}</p>
                  {/if}
                </div>
              {/if}
            </div>
          {/if}
          {#if exchangeStatusMsg}
            <p class="nk-muted" data-testid="exchange-status-msg">{exchangeStatusMsg}</p>
          {/if}
          {#if lastOpenedWorkbookUid}
            <p class="nk-mono" data-testid="exchange-opened-wb-uid">{lastOpenedWorkbookUid}</p>
          {/if}
          {#if activeImportSession}
            <p class="nk-mono" data-testid="exchange-import-session-status">
              {activeImportSession.session_uid} · {activeImportSession.status}
            </p>
          {/if}
          {#if exchangePolicy}
            <p class="nk-muted" data-testid="exchange-policy-summary">
              {t("file.exchange.policy_label")}: {exchangePolicy.original_access} ·
              {t("file.exchange.derivations_count")}: {exchangeDerivations.length}
            </p>
          {/if}
        </div>
      {/if}

      <div class="nk-card" style="margin-bottom: 0.75rem;" data-testid="file-ai-analysis-panel">
        <h4 style="margin-top: 0;">{t("files.ai.title")}</h4>
        <form onsubmit={handleAnalyzeFileWithAi} style="display: flex; flex-direction: column; gap: 0.5rem;">
          <label class="nk-row" style="gap: 0.4rem;">
            <input
              type="checkbox"
              data-testid="file-ai-ocr-checkbox"
              bind:checked={aiOcrAuthorized}
            />
            <span>{t("files.ai.ocr_label")}</span>
          </label>
          <div class="nk-row" style="gap: 0.5rem; flex-wrap: wrap;">
            <label class="nk-sr-only" for="nk-file-ai-prompt">{t("files.ai.prompt_label")}</label>
            <input
              id="nk-file-ai-prompt"
              class="nk-input"
              style="flex: 1; min-width: 14rem;"
              type="text"
              placeholder={t("files.ai.prompt_placeholder")}
              data-testid="file-ai-prompt-input"
              bind:value={aiPrompt}
            />
            <button
              type="submit"
              class="nk-button nk-button-primary"
              disabled={aiBusy}
              data-testid="file-ai-analyze-btn"
            >
              {aiBusy ? t("files.ai.analyzing") : t("files.ai.analyze_btn")}
            </button>
          </div>
        </form>

        {#if aiErrMsg}
          <div class="nk-alert-error" role="alert" style="margin-top: 0.5rem;" data-testid="file-ai-error">
            {aiErrMsg}
          </div>
        {/if}

        {#if latestAiAnalysis}
          <div class="nk-card" style="margin-top: 0.5rem;" data-testid="file-ai-latest">
            <div class="nk-row" style="gap: 0.5rem; flex-wrap: wrap; align-items: center;">
              <strong data-testid="file-ai-status">
                {t("files.ai.status_label")}: {latestAiAnalysis.status}
              </strong>
              <span class="nk-mono">{latestAiAnalysis.analysis_uid}</span>
              {#if latestAiAnalysis.sharing_suspended}
                <span class="nk-badge" data-testid="file-ai-suspended-badge">
                  {t("files.ai.sharing_suspended")}
                </span>
              {/if}
            </div>
            {#if latestAiAnalysis.unparsed_reason}
              <p class="nk-muted" style="margin: 0.35rem 0 0 0;" data-testid="file-ai-unparsed-reason">
                {t("files.ai.unparsed_reason")}: {latestAiAnalysis.unparsed_reason}
              </p>
            {/if}
            {#if latestAiAnalysis.unread_pages.length > 0}
              <p class="nk-muted" style="margin: 0.35rem 0 0 0;" data-testid="file-ai-unread-pages">
                {t("files.ai.unread_pages")}: {latestAiAnalysis.unread_pages.join(", ")}
              </p>
            {/if}
            {#if latestAiAnalysis.extracted_text}
              <div style="margin-top: 0.4rem;">
                <span class="nk-muted">{t("files.ai.extracted_text")}:</span>
                <pre style="white-space: pre-wrap; margin: 0.25rem 0 0 0;" data-testid="file-ai-extracted-text">{latestAiAnalysis.extracted_text}</pre>
              </div>
            {/if}
          </div>
        {/if}

        <div style="margin-top: 0.6rem;">
          <h5 style="margin: 0 0 0.35rem 0;">{t("files.ai.history_title")}</h5>
          {#if aiAnalyses.length === 0}
            <p class="nk-muted" style="margin: 0;" data-testid="file-ai-empty">{t("files.ai.empty")}</p>
          {:else}
            <ul class="nk-list" data-testid="file-ai-analyses-list">
              {#each aiAnalyses as anl (anl.analysis_uid)}
                <li class="nk-list-item" data-testid={`file-ai-item-${anl.analysis_uid}`}>
                  <div>
                    <span class="nk-mono">{anl.analysis_uid}</span>
                    <span class="nk-muted"> · {anl.status} · {anl.analysis_kind}</span>
                    {#if anl.sharing_suspended}
                      <span class="nk-badge" style="margin-left: 0.4rem;" data-testid={`file-ai-suspended-${anl.analysis_uid}`}>
                        {t("files.ai.sharing_suspended")}
                      </span>
                    {/if}
                    {#if anl.unread_pages.length > 0}
                      <span class="nk-muted"> · {t("files.ai.unread_pages")}: {anl.unread_pages.join(", ")}</span>
                    {/if}
                    {#if anl.unparsed_reason}
                      <span class="nk-muted"> · {anl.unparsed_reason}</span>
                    {/if}
                  </div>
                </li>
              {/each}
            </ul>
          {/if}
        </div>
      </div>

      {#if deleteImpact}
        <div class="nk-card" style="margin-bottom: 0.75rem;" data-testid="file-delete-impact-panel">
          <p data-testid="file-impact-summary">
            {t("file.action.versions")}: {deleteImpact.version_count} ·
            <span data-testid="file-impact-refs">{deleteImpact.reference_count}</span> ·
            {t("comment.title")}: {deleteImpact.comment_count}
          </p>
          <button
            type="button"
            class="nk-button nk-button-danger"
            data-testid="confirm-soft-delete-file"
            onclick={() => void confirmSoftDelete()}
          >
            {t("project.delete.btn")}
          </button>
        </div>
      {/if}

      {#if preview}
        <div class="nk-card" style="margin-bottom: 0.75rem;" data-testid="file-preview-panel">
          <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
            <strong>{t("file.action.preview")} · {preview.preview_kind}</strong>
            <span class="nk-mono" data-testid="preview-source-anchor">{preview.source_anchor}</span>
          </div>
          {#if preview.total_pages > 1}
            <div class="nk-row" style="gap: 0.5rem; margin-bottom: 0.5rem;">
              <button
                type="button"
                class="nk-button"
                disabled={preview.page <= 1}
                aria-label={t("file.preview.prev_page")}
                title={t("file.preview.prev_page")}
                data-testid="preview-prev-page"
                onclick={() => preview && void loadPreview(preview.file_uid, preview.page - 1)}
              >
                -
              </button>
              <span data-testid="preview-page-indicator">{preview.page} / {preview.total_pages}</span>
              <button
                type="button"
                class="nk-button"
                disabled={preview.page >= preview.total_pages}
                aria-label={t("file.preview.next_page")}
                title={t("file.preview.next_page")}
                data-testid="preview-next-page"
                onclick={() => preview && void loadPreview(preview.file_uid, preview.page + 1)}
              >
                +
              </button>
            </div>
          {/if}
          {#if preview.preview_kind === "image" && preview.thumbnail_path}
            <div>
              <div class="nk-row" style="gap: 0.45rem; align-items: center; margin-bottom: 0.5rem;">
                <span class="nk-muted" data-testid="preview-rotation">{preview.rotation_degrees}°</span>
                <button
                  type="button"
                  class="nk-button"
                  disabled={previewZoom <= 0.5}
                  aria-label={t("file.preview.zoom_out")}
                  title={t("file.preview.zoom_out")}
                  data-testid="preview-zoom-out"
                  onclick={() => (previewZoom = Math.max(0.5, Math.round((previewZoom - 0.25) * 100) / 100))}
                >
                  −
                </button>
                <button
                  type="button"
                  class="nk-button"
                  aria-label={t("file.preview.zoom_reset")}
                  title={t("file.preview.zoom_reset")}
                  data-testid="preview-zoom-reset"
                  onclick={() => (previewZoom = 1)}
                >
                  {Math.round(previewZoom * 100)}%
                </button>
                <button
                  type="button"
                  class="nk-button"
                  disabled={previewZoom >= 2.5}
                  aria-label={t("file.preview.zoom_in")}
                  title={t("file.preview.zoom_in")}
                  data-testid="preview-zoom-in"
                  onclick={() => (previewZoom = Math.min(2.5, Math.round((previewZoom + 0.25) * 100) / 100))}
                >
                  +
                </button>
              </div>
              <img
                src={preview.thumbnail_path}
                alt={preview.name}
                style={`max-width: 100%; max-height: 16rem; transform: rotate(${preview.rotation_degrees}deg)${previewZoom !== 1 ? ` scale(${previewZoom})` : ""};`}
                data-testid="preview-image"
              />
            </div>
          {:else if preview.preview_kind === "archive"}
            <ul class="nk-list" data-testid="preview-archive-entries">
              {#each preview.archive_entries as ent (ent.name)}
                <li class="nk-list-item">
                  <span>{ent.name}</span>
                  <span class="nk-mono">{ent.source_anchor} ({ent.uncompressed_size} B)</span>
                </li>
              {/each}
            </ul>
          {:else if preview.scanned_no_text}
            <p class="nk-muted" data-testid="preview-scanned-notice">{t("ui.state.empty_title")}</p>
          {:else if preview.text !== null}
            <pre style="white-space: pre-wrap; margin: 0;" data-testid="preview-text">{preview.text}</pre>
          {:else}
            <p class="nk-muted" data-testid="preview-unparsed-reason">
              {preview.parse_error_reason || t("ui.state.empty_title")}
            </p>
          {/if}
        </div>
      {/if}

      <h4>{t("file.action.versions")}</h4>
      <ul class="nk-list" data-testid="file-versions-list">
        {#each versions as v (v.version_uid)}
          <li class="nk-list-item" data-testid={`version-row-${v.version_no}`}>
            <span>v{v.version_no} · {v.size_bytes} B · {v.parse_status}</span>
            <a class="nk-button" href={v.download_path} data-testid={`version-dl-${v.version_no}`}>
              {t("file.action.download")}
            </a>
          </li>
        {/each}
      </ul>

      <div style="margin-top: 1rem;">
        <CommentThread
          {t}
          {projectUid}
          resourceType="file"
          resourceUid={selectedFile.file_uid}
          {canWrite}
        />
      </div>
    </div>
  {/if}
</div>

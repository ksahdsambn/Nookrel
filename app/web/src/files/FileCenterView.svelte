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
    canWrite = true,
  }: {
    t: Translator;
    projectUid: string;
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
  let moveTarget = $state<string>("");
  let deleteImpact = $state<DeleteImpact | null>(null);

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

  async function selectFile(f: FileEntry): Promise<void> {
    selectedFile = f;
    deleteImpact = null;
    preview = null;
    moveTarget = f.folder_uid ?? "";
    try {
      const res = await apiRequest<{ versions: FileVersionItem[] }>(
        `/api/v1/projects/${projectUid}/files/${f.file_uid}/versions`,
      );
      versions = res.versions;
      await loadPreview(f.file_uid, 1);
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
                data-testid="preview-next-page"
                onclick={() => preview && void loadPreview(preview.file_uid, preview.page + 1)}
              >
                +
              </button>
            </div>
          {/if}
          {#if preview.preview_kind === "image" && preview.thumbnail_path}
            <div>
              <span class="nk-muted" data-testid="preview-rotation">{preview.rotation_degrees}°</span>
              <img
                src={preview.thumbnail_path}
                alt={preview.name}
                style={`max-width: 100%; max-height: 16rem; transform: rotate(${preview.rotation_degrees}deg);`}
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

<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";
  import type { Locale } from "../i18n/index";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface ProjectBrief {
    project_uid: string;
    name: string;
    status: string;
  }

  interface MissingItemRecord {
    resource_type: string;
    resource_uid: string;
    reason: string;
  }

  interface ProjectExportMeta {
    export_uid: string;
    project_uid: string;
    project_name: string;
    format_version: string;
    manifest_sha256: string;
    package_sha256: string;
    package_size_bytes: number;
    object_counts: Record<string, number>;
    excluded_categories: string[];
    missing_items: MissingItemRecord[];
    created_at_ms: number;
  }

  interface ExportVerificationReport {
    ok: boolean;
    export_uid: string;
    format_version: string;
    source_project_uid: string;
    source_project_name: string;
    manifest_sha256: string;
    object_counts: Record<string, number>;
    excluded_categories: string[];
    missing_items: MissingItemRecord[];
    errors?: string[];
  }

  interface ProposedPermEntry {
    user_uid: string;
    username?: string;
    role: string;
  }

  interface ProjectImportBatchRecord {
    import_uid: string;
    source_export_uid: string;
    target_project_uid: string;
    status: string;
    proposed_permission_map?: ProposedPermEntry[];
    proposed_permission_mappings?: ProposedPermEntry[];
    counts?: Record<string, number>;
    missing_items?: MissingItemRecord[];
    created_at_ms: number;
    confirmed_at_ms?: number | null;
  }

  interface PermSelectionDraft {
    included: boolean;
    role: string;
  }

  let {
    t,
    locale = "zh-CN",
  }: {
    t: Translator;
    locale?: Locale;
  } = $props();

  let projects = $state<ProjectBrief[]>([]);
  let selectedProjectUid = $state("");
  let exportsList = $state<ProjectExportMeta[]>([]);
  let importsList = $state<ProjectImportBatchRecord[]>([]);
  let verifyResult = $state<ExportVerificationReport | null>(null);
  let permDrafts = $state<Record<string, Record<string, PermSelectionDraft>>>({});
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      const apiErr = err as ApiError;
      const translated = t(apiErr.message_id);
      if (translated && translated !== apiErr.message_id) return translated;
      if (apiErr.message) return apiErr.message;
    }
    return t("system.error.internal");
  }

  function formatTs(ms: number): string {
    try {
      return new Intl.DateTimeFormat(locale, {
        dateStyle: "short",
        timeStyle: "short",
      }).format(new Date(ms));
    } catch {
      return new Date(ms).toISOString();
    }
  }

  function proposedOf(b: ProjectImportBatchRecord): ProposedPermEntry[] {
    return b.proposed_permission_map ?? b.proposed_permission_mappings ?? [];
  }

  function formatCounts(counts: Record<string, number> | undefined): string {
    if (!counts) return "-";
    return Object.entries(counts)
      .map(([k, v]) => `${k}: ${v}`)
      .join(" · ");
  }

  function setPermIncluded(importUid: string, userUid: string, included: boolean): void {
    const batchMap = permDrafts[importUid] ?? {};
    const cur = batchMap[userUid] ?? { included: true, role: "viewer" };
    permDrafts = {
      ...permDrafts,
      [importUid]: { ...batchMap, [userUid]: { ...cur, included } },
    };
  }

  function setPermRole(importUid: string, userUid: string, role: string): void {
    const batchMap = permDrafts[importUid] ?? {};
    const cur = batchMap[userUid] ?? { included: true, role: "viewer" };
    permDrafts = {
      ...permDrafts,
      [importUid]: { ...batchMap, [userUid]: { ...cur, role } },
    };
  }

  function ensurePermDrafts(batches: ProjectImportBatchRecord[]): void {
    const next = { ...permDrafts };
    for (const b of batches) {
      if (!next[b.import_uid]) {
        const map: Record<string, PermSelectionDraft> = {};
        for (const p of proposedOf(b)) {
          map[p.user_uid] = { included: true, role: p.role || "viewer" };
        }
        next[b.import_uid] = map;
      }
    }
    permDrafts = next;
  }

  async function loadExports(puid: string): Promise<void> {
    if (!puid) {
      exportsList = [];
      return;
    }
    try {
      const res = await apiRequest<{ exports: ProjectExportMeta[] }>(
        `/api/v1/projects/${encodeURIComponent(puid)}/exports`,
      );
      exportsList = res.exports ?? [];
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function loadImports(): Promise<void> {
    try {
      const res = await apiRequest<{ imports: ProjectImportBatchRecord[] }>(
        "/api/v1/projects/imports",
      );
      importsList = res.imports ?? [];
      ensurePermDrafts(importsList);
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function loadAll(): Promise<void> {
    errorMsg = null;
    try {
      const projRes = await apiRequest<{ projects: ProjectBrief[] }>(
        "/api/v1/projects?include_archived=true",
      );
      projects = projRes.projects ?? [];
      const first = projects[0];
      if (!selectedProjectUid && first) {
        selectedProjectUid = first.project_uid;
      }
      await Promise.all([
        selectedProjectUid ? loadExports(selectedProjectUid) : Promise.resolve(),
        loadImports(),
      ]);
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function handleCreateExport(): Promise<void> {
    if (!selectedProjectUid) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<ProjectExportMeta>(
        `/api/v1/projects/${encodeURIComponent(selectedProjectUid)}/exports`,
        { method: "POST", csrf: true, body: {} },
      );
      infoMsg = t("settings.export.created_ok");
      await loadExports(selectedProjectUid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleVerifyExport(exportUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      verifyResult = await apiRequest<ExportVerificationReport>(
        "/api/v1/projects/exports/verify",
        {
          method: "POST",
          csrf: true,
          body: { export_uid: exportUid },
        },
      );
      infoMsg = verifyResult.ok
        ? t("settings.export.verify_ok")
        : t("settings.export.verify_fail");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleReimportExport(exp: ProjectExportMeta): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<ProjectImportBatchRecord>("/api/v1/projects/exports/import", {
        method: "POST",
        csrf: true,
        body: {
          export_uid: exp.export_uid,
          target_project_name: `${exp.project_name} (Import)`,
        },
      });
      infoMsg = t("settings.export.reimported_ok");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleConfirmPermissions(batch: ProjectImportBatchRecord): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const batchMap = permDrafts[batch.import_uid] ?? {};
      const mappings = proposedOf(batch)
        .filter((p) => batchMap[p.user_uid]?.included ?? true)
        .map((p) => ({
          user_uid: p.user_uid,
          role: batchMap[p.user_uid]?.role ?? p.role ?? "viewer",
        }));
      await apiRequest<ProjectImportBatchRecord>(
        `/api/v1/projects/imports/${encodeURIComponent(batch.import_uid)}/confirm-permissions`,
        {
          method: "POST",
          csrf: true,
          body: { mappings },
        },
      );
      infoMsg = t("settings.export.perms_confirmed_ok");
      await loadImports();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    void loadAll();
  });
</script>

<div>
  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="export-import-error">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="export-import-info">{infoMsg}</div>
  {/if}

  <!-- Project Export Section -->
  <section class="nk-card" data-testid="project-export-panel">
    <h3 style="margin-top: 0;">{t("settings.export.title")}</h3>
    <p class="nk-muted" style="margin-top: 0;">{t("settings.export.subtitle")}</p>

    <div class="nk-row" style="gap: 0.75rem; align-items: flex-end; margin-bottom: 1rem;">
      <div class="nk-field" style="flex: 1; min-width: 14rem; margin-bottom: 0;">
        <label for="nk-exp-proj">{t("settings.export.project_label")}</label>
        <select
          id="nk-exp-proj"
          class="nk-input"
          data-testid="export-project-select"
          bind:value={selectedProjectUid}
          onchange={() => void loadExports(selectedProjectUid)}
        >
          {#each projects as p (p.project_uid)}
            <option value={p.project_uid}>
              {p.name}{p.status === "archived" ? ` (${t("settings.export.archived_tag")})` : ""}
            </option>
          {/each}
        </select>
      </div>
      <button
        type="button"
        class="nk-button nk-button-primary"
        disabled={busy || !selectedProjectUid}
        data-testid="create-project-export-btn"
        onclick={() => void handleCreateExport()}
      >
        {t("settings.export.create_btn")}
      </button>
    </div>

    {#if verifyResult}
      <div
        class={verifyResult.ok ? "nk-alert-success" : "nk-alert-error"}
        role="status"
        data-testid="export-verify-result"
        data-verify-ok={verifyResult.ok ? "true" : "false"}
      >
        <strong>
          {verifyResult.ok ? t("settings.export.verify_ok") : t("settings.export.verify_fail")}
        </strong>
        <div>
          <code>{verifyResult.export_uid}</code> · <code>{verifyResult.manifest_sha256.slice(0, 16)}</code>
        </div>
        <div>{t("settings.export.counts_label")}: {formatCounts(verifyResult.object_counts)}</div>
        <div>
          {t("settings.export.excluded_label")}: {verifyResult.excluded_categories.join(", ")}
        </div>
      </div>
    {/if}

    <h4>{t("settings.export.list_title")}</h4>
    {#if exportsList.length === 0}
      <p class="nk-muted">{t("settings.export.list_empty")}</p>
    {:else}
      <ul class="nk-list" data-testid="project-exports-list">
        {#each exportsList as exp (exp.export_uid)}
          <li
            class="nk-list-item"
            style="flex-direction: column; align-items: stretch; gap: 0.45rem;"
            data-testid={`export-row-${exp.export_uid}`}
          >
            <div class="nk-row" style="justify-content: space-between;">
              <div>
                <strong>{exp.project_name}</strong>
                <span class="nk-muted">
                  · <code>{exp.export_uid}</code> · {formatTs(exp.created_at_ms)}
                </span>
              </div>
              <div class="nk-row" style="gap: 0.4rem;">
                <a
                  class="nk-button"
                  style="text-decoration: none;"
                  href={`/api/v1/projects/${encodeURIComponent(exp.project_uid)}/exports/${encodeURIComponent(exp.export_uid)}/download`}
                  download
                >
                  {t("settings.export.download_btn")}
                </a>
                <button
                  type="button"
                  class="nk-button"
                  disabled={busy}
                  data-testid={`verify-export-${exp.export_uid}`}
                  onclick={() => void handleVerifyExport(exp.export_uid)}
                >
                  {t("settings.export.verify_btn")}
                </button>
                <button
                  type="button"
                  class="nk-button nk-button-primary"
                  disabled={busy}
                  data-testid={`reimport-export-${exp.export_uid}`}
                  onclick={() => void handleReimportExport(exp)}
                >
                  {t("settings.export.reimport_btn")}
                </button>
              </div>
            </div>
            <div class="nk-muted" style="font-size: 0.85rem;">
              <div>
                {t("settings.export.sha256_label")}: <code>{exp.package_sha256.slice(0, 20)}</code> ·
                {t("settings.export.counts_label")}: {formatCounts(exp.object_counts)}
              </div>
              <div data-testid={`export-excluded-${exp.export_uid}`}>
                {t("settings.export.excluded_label")}: {exp.excluded_categories.join(", ")}
              </div>
              {#if exp.missing_items.length > 0}
                <div>
                  {t("settings.export.missing_label")}:
                  {exp.missing_items.map((m) => `${m.resource_type}:${m.resource_uid}`).join(", ")}
                </div>
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </section>

  <!-- Project Import Batches & Permission Mapping Confirmation -->
  <section class="nk-card" data-testid="project-imports-panel">
    <h3 style="margin-top: 0;">{t("settings.export.imports_title")}</h3>
    {#if importsList.length === 0}
      <p class="nk-muted">{t("settings.export.imports_empty")}</p>
    {:else}
      <ul class="nk-list">
        {#each importsList as batch (batch.import_uid)}
          {@const proposed = proposedOf(batch)}
          <li
            class="nk-list-item"
            style="flex-direction: column; align-items: stretch; gap: 0.5rem;"
            data-testid={`import-batch-${batch.import_uid}`}
            data-import-status={batch.status}
            data-target-project-uid={batch.target_project_uid}
          >
            <div class="nk-row" style="justify-content: space-between;">
              <div>
                <strong><code>{batch.import_uid}</code></strong>
                <span class="nk-muted">
                  · <code>{batch.target_project_uid}</code> · {formatTs(batch.created_at_ms)}
                </span>
              </div>
              <span
                style={batch.status === "completed"
                  ? "display: inline-block; padding: 0.1rem 0.5rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: var(--nk-success-bg); color: var(--nk-success); border: 1px solid #bbf7d0;"
                  : "display: inline-block; padding: 0.1rem 0.5rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: #fffbeb; color: #92400e; border: 1px solid #f59e0b;"}
              >
                {batch.status === "completed"
                  ? t("settings.export.status_completed")
                  : t("settings.export.status_pending")}
              </span>
            </div>

            {#if batch.counts}
              <div class="nk-muted" style="font-size: 0.85rem;">
                {t("settings.export.counts_label")}: {formatCounts(batch.counts)}
              </div>
            {/if}

            {#if batch.status === "pending_permission_confirm"}
              <div
                style="padding: 0.6rem; border-radius: var(--nk-radius); background: var(--nk-surface-subtle); border: 1px solid var(--nk-border);"
              >
                <p class="nk-muted" style="margin-top: 0;">{t("settings.export.pending_notice")}</p>
                {#if proposed.length > 0}
                  <ul class="nk-list" style="margin-bottom: 0.6rem;">
                    {#each proposed as p (p.user_uid)}
                      {@const draft = permDrafts[batch.import_uid]?.[p.user_uid]}
                      {#if draft}
                        <li class="nk-list-item" style="background: var(--nk-surface);">
                          <label class="nk-row" style="gap: 0.35rem;">
                            <input
                              type="checkbox"
                              checked={draft.included}
                              onchange={(e) =>
                                setPermIncluded(
                                  batch.import_uid,
                                  p.user_uid,
                                  (e.currentTarget as HTMLInputElement).checked,
                                )}
                            />
                            <span>{p.username || p.user_uid}</span>
                          </label>
                          <label class="nk-sr-only" for={`imp-role-${batch.import_uid}-${p.user_uid}`}>
                            {p.username || p.user_uid}
                          </label>
                          <select
                            id={`imp-role-${batch.import_uid}-${p.user_uid}`}
                            class="nk-input"
                            style="width: auto;"
                            value={draft.role}
                            onchange={(e) =>
                              setPermRole(
                                batch.import_uid,
                                p.user_uid,
                                (e.currentTarget as HTMLSelectElement).value,
                              )}
                          >
                            <option value="project_admin">{t("settings.export.role_project_admin")}</option>
                            <option value="editor">{t("settings.export.role_editor")}</option>
                            <option value="viewer">{t("settings.export.role_viewer")}</option>
                          </select>
                        </li>
                      {/if}
                    {/each}
                  </ul>
                {/if}
                <button
                  type="button"
                  class="nk-button nk-button-primary"
                  disabled={busy}
                  data-testid={`confirm-import-perms-${batch.import_uid}`}
                  onclick={() => void handleConfirmPermissions(batch)}
                >
                  {t("settings.export.confirm_perms_btn")}
                </button>
              </div>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  </section>
</div>

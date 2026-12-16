<script lang="ts">
  import { apiRequest, type ApiError } from "../api/client";
  import type { MessageParams } from "../i18n/index";
  import {
    buildWorkbookOpsFromDraft,
    decodeBase64ToBytes,
    extractConflictVersions,
    isVersionConflictError,
    opPlanStatusI18nKey,
    type AiWorkbookOpKind,
    type AiWorkbookOpPlanDetail,
    type CommitWorkbookOpsResponse,
    type ExportWorkbookAiResponse,
    type PreviewWorkbookOpsResponse,
    type WorkbookJobStatusDto,
  } from "./workbookOpsHelpers";

  type Translator = (id: string, params?: MessageParams) => string;

  interface SheetChoice {
    sheet_uid: string;
    name: string;
  }

  let {
    t,
    projectUid,
    workbookUid,
    workbookName,
    sheets,
    activeSheetUid = "",
    currentSelectionRange = "A1:B2",
    leaseToken = null,
    canWrite = true,
    onClose,
    onMutated,
  }: {
    t: Translator;
    projectUid: string;
    workbookUid: string;
    workbookName: string;
    sheets: SheetChoice[];
    activeSheetUid?: string;
    currentSelectionRange?: string;
    leaseToken?: string | null;
    canWrite?: boolean;
    onClose?: () => void;
    onMutated?: () => void;
  } = $props();

  let targetSheetUid = $state("");
  let opKind = $state<AiWorkbookOpKind>("edit_selection");
  let planTitle = $state("");
  let rangeA1 = $state("A1:B2");
  let editLines = $state("B2=50");
  let appendLines = $state("");
  let formulaLines = $state("");
  let styleBold = $state(true);
  let styleBgColor = $state("#fef3c7");
  let styleNumberFormat = $state("");
  let newSheetName = $state("");

  let opPlan = $state<AiWorkbookOpPlanDetail | null>(null);
  let lastCommit = $state<CommitWorkbookOpsResponse | null>(null);
  let lastRecalcJob = $state<WorkbookJobStatusDto | null>(null);
  let conflictInfo = $state<{ boundVersion: number | null; currentVersion: number | null } | null>(null);

  let exportFormat = $state<"xlsx" | "pdf">("xlsx");
  let exportReceipt = $state<ExportWorkbookAiResponse | null>(null);

  let busy = $state(false);
  let exportBusy = $state(false);
  let errorMsg = $state<string | null>(null);
  let noticeMsg = $state<string | null>(null);

  $effect(() => {
    if (!targetSheetUid) {
      targetSheetUid = activeSheetUid || sheets[0]?.sheet_uid || "";
    }
  });

  function useActiveSelectionRange(): void {
    if (currentSelectionRange) {
      rangeA1 = currentSelectionRange;
    }
  }

  async function previewOps(): Promise<void> {
    const ops = buildWorkbookOpsFromDraft({
      opKind,
      sheetUid: targetSheetUid,
      rangeA1,
      editLines,
      appendLines,
      formulaLines,
      styleBold,
      styleBgColor,
      styleNumberFormat,
      newSheetName,
    });
    if (ops.length === 0) {
      errorMsg = t("ai.wb_ops.error.invalid_ops");
      return;
    }
    busy = true;
    errorMsg = null;
    noticeMsg = null;
    conflictInfo = null;
    lastCommit = null;
    try {
      const body: Record<string, unknown> = { ops };
      const trimmedTitle = planTitle.trim();
      if (trimmedTitle) body.title = trimmedTitle;
      const res = await apiRequest<PreviewWorkbookOpsResponse>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/workbooks/${encodeURIComponent(workbookUid)}/ops/preview`,
        {
          method: "POST",
          csrf: true,
          body,
        },
      );
      opPlan = res.op_plan;
      noticeMsg = t("ai.wb_ops.preview_ready", {
        version: res.op_plan.bound_version,
        diffs: res.op_plan.diffs.length,
      });
    } catch (err) {
      const apiErr = err as ApiError;
      errorMsg = apiErr.message || t("system.error.internal");
    } finally {
      busy = false;
    }
  }

  async function repreviewOps(): Promise<void> {
    if (!opPlan) return;
    busy = true;
    errorMsg = null;
    noticeMsg = null;
    try {
      const res = await apiRequest<{ op_plan: AiWorkbookOpPlanDetail }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/workbooks/${encodeURIComponent(workbookUid)}/ops/${encodeURIComponent(opPlan.op_plan_uid)}/repreview`,
        {
          method: "POST",
          csrf: true,
          body: {},
        },
      );
      opPlan = res.op_plan;
      conflictInfo = null;
      noticeMsg = t("ai.wb_ops.repreview_ready", {
        version: res.op_plan.bound_version,
        diffs: res.op_plan.diffs.length,
      });
    } catch (err) {
      const apiErr = err as ApiError;
      errorMsg = apiErr.message || t("system.error.internal");
    } finally {
      busy = false;
    }
  }

  async function commitOps(): Promise<void> {
    if (!opPlan) return;
    busy = true;
    errorMsg = null;
    noticeMsg = null;
    try {
      const body: Record<string, unknown> = {
        confirmed: true,
        run_recalc: true,
      };
      if (leaseToken) body.lease_token = leaseToken;
      const res = await apiRequest<CommitWorkbookOpsResponse>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/workbooks/${encodeURIComponent(workbookUid)}/ops/${encodeURIComponent(opPlan.op_plan_uid)}/commit`,
        {
          method: "POST",
          csrf: true,
          body,
        },
      );
      opPlan = res.op_plan;
      lastCommit = res;
      lastRecalcJob = res.recalc_job ?? null;
      conflictInfo = null;
      noticeMsg = t("ai.wb_ops.commit_done", { version: res.applied_version });
      onMutated?.();
    } catch (err) {
      const apiErr = err as ApiError;
      if (isVersionConflictError(apiErr)) {
        conflictInfo = extractConflictVersions(apiErr);
        errorMsg = t("ai.wb_ops.error.version_conflict");
      } else {
        errorMsg = apiErr.message || t("system.error.internal");
      }
    } finally {
      busy = false;
    }
  }

  async function runHeadlessExport(): Promise<void> {
    exportBusy = true;
    errorMsg = null;
    try {
      const res = await apiRequest<ExportWorkbookAiResponse>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/workbooks/${encodeURIComponent(workbookUid)}/export`,
        {
          method: "POST",
          csrf: true,
          body: {
            format: exportFormat,
            verify_readback: true,
          },
        },
      );
      exportReceipt = res;
      if (
        res.base64_data &&
        typeof document !== "undefined" &&
        typeof URL.createObjectURL === "function"
      ) {
        const bytes = decodeBase64ToBytes(res.base64_data);
        const blob = new Blob([bytes], {
          type: res.content_type || "application/octet-stream",
        });
        const href = URL.createObjectURL(blob);
        const link = document.createElement("a");
        link.href = href;
        link.download = res.filename || `workbook.${res.format}`;
        document.body.appendChild(link);
        link.click();
        link.remove();
        URL.revokeObjectURL(href);
      }
    } catch (err) {
      const apiErr = err as ApiError;
      errorMsg = apiErr.message || t("system.error.internal");
    } finally {
      exportBusy = false;
    }
  }

  function resetPlan(): void {
    opPlan = null;
    lastCommit = null;
    lastRecalcJob = null;
    conflictInfo = null;
    errorMsg = null;
    noticeMsg = null;
  }
</script>

<section
  class="nk-card nk-wb-ai-panel"
  data-testid="ai-wb-ops-panel"
  aria-label={t("ai.wb_ops.title")}
>
  <div class="nk-row nk-wb-ai-header">
    <div>
      <h3 class="nk-wb-ai-heading">{t("ai.wb_ops.title")}</h3>
      <p class="nk-muted nk-wb-ai-sub">
        {t("ai.wb_ops.subtitle", { workbook: workbookName })}
      </p>
    </div>
    {#if onClose}
      <button
        type="button"
        class="nk-button"
        data-testid="ai-wb-ops-close-btn"
        onclick={onClose}
      >
        {t("ai.wb_ops.close")}
      </button>
    {/if}
  </div>

  {#if errorMsg}
    <p class="nk-error" role="alert" data-testid="ai-wb-error">{errorMsg}</p>
  {/if}

  {#if noticeMsg}
    <p class="nk-wb-ai-notice" role="status" aria-live="polite" data-testid="ai-wb-notice">
      {noticeMsg}
    </p>
  {/if}

  <!-- Section 1: Compose Operation -->
  <div class="nk-wb-ai-section" data-testid="ai-wb-ops-composer">
    <h4 class="nk-wb-ai-subheading">{t("ai.wb_ops.compose_heading")}</h4>
    <p class="nk-muted nk-wb-ai-note">{t("ai.wb_ops.compose_note")}</p>

    {#if !canWrite}
      <p class="nk-muted">{t("ai.wb_ops.read_only")}</p>
    {:else}
      <div class="nk-row nk-wb-ai-controls">
        <div class="nk-wb-ai-field">
          <label class="nk-label" for="ai-wb-op-select">{t("ai.wb_ops.op_label")}</label>
          <select
            id="ai-wb-op-select"
            class="nk-input"
            bind:value={opKind}
            data-testid="ai-wb-op-select"
          >
            <option value="edit_selection">{t("ai.wb_ops.op.edit_selection")}</option>
            <option value="append_rows">{t("ai.wb_ops.op.append_rows")}</option>
            <option value="set_formulas">{t("ai.wb_ops.op.set_formulas")}</option>
            <option value="set_styles">{t("ai.wb_ops.op.set_styles")}</option>
            <option value="create_sheet">{t("ai.wb_ops.op.create_sheet")}</option>
          </select>
        </div>

        {#if opKind !== "create_sheet"}
          <div class="nk-wb-ai-field">
            <label class="nk-label" for="ai-wb-sheet-select">{t("ai.wb_ops.sheet_label")}</label>
            <select
              id="ai-wb-sheet-select"
              class="nk-input"
              bind:value={targetSheetUid}
              data-testid="ai-wb-sheet-select"
            >
              {#each sheets as sh (sh.sheet_uid)}
                <option value={sh.sheet_uid}>{sh.name}</option>
              {/each}
            </select>
          </div>
        {/if}

        <div class="nk-wb-ai-field">
          <label class="nk-label" for="ai-wb-title-input">{t("ai.wb_ops.plan_title_label")}</label>
          <input
            id="ai-wb-title-input"
            class="nk-input"
            type="text"
            bind:value={planTitle}
            placeholder={t("ai.wb_ops.plan_title_placeholder")}
            data-testid="ai-wb-title-input"
          />
        </div>
      </div>

      {#if opKind === "edit_selection"}
        <div class="nk-row nk-wb-ai-controls">
          <div class="nk-wb-ai-field">
            <label class="nk-label" for="ai-wb-range-input">{t("ai.wb_ops.range_label")}</label>
            <input
              id="ai-wb-range-input"
              class="nk-input"
              type="text"
              bind:value={rangeA1}
              data-testid="ai-wb-range-input"
            />
          </div>
          <button
            type="button"
            class="nk-button"
            data-testid="ai-wb-use-selection-btn"
            onclick={useActiveSelectionRange}
          >
            {t("ai.wb_ops.use_selection_btn", { range: currentSelectionRange })}
          </button>
        </div>
        <div class="nk-wb-ai-field">
          <label class="nk-label" for="ai-wb-cells-input">{t("ai.wb_ops.cells_label")}</label>
          <textarea
            id="ai-wb-cells-input"
            class="nk-input nk-wb-ai-textarea"
            rows="2"
            bind:value={editLines}
            placeholder={t("ai.wb_ops.cells_placeholder")}
            data-testid="ai-wb-cells-input"
          ></textarea>
        </div>
      {:else if opKind === "append_rows"}
        <div class="nk-wb-ai-field">
          <label class="nk-label" for="ai-wb-append-input">{t("ai.wb_ops.append_label")}</label>
          <textarea
            id="ai-wb-append-input"
            class="nk-input nk-wb-ai-textarea"
            rows="2"
            bind:value={appendLines}
            placeholder={t("ai.wb_ops.append_placeholder")}
            data-testid="ai-wb-append-input"
          ></textarea>
        </div>
      {:else if opKind === "set_formulas"}
        <div class="nk-wb-ai-field">
          <label class="nk-label" for="ai-wb-formulas-input">{t("ai.wb_ops.formulas_label")}</label>
          <textarea
            id="ai-wb-formulas-input"
            class="nk-input nk-wb-ai-textarea"
            rows="2"
            bind:value={formulaLines}
            placeholder={t("ai.wb_ops.formulas_placeholder")}
            data-testid="ai-wb-formulas-input"
          ></textarea>
        </div>
      {:else if opKind === "set_styles"}
        <div class="nk-row nk-wb-ai-controls">
          <div class="nk-wb-ai-field">
            <label class="nk-label" for="ai-wb-style-range-input">{t("ai.wb_ops.range_label")}</label>
            <input
              id="ai-wb-style-range-input"
              class="nk-input"
              type="text"
              bind:value={rangeA1}
              data-testid="ai-wb-range-input"
            />
          </div>
          <label class="nk-wb-ai-check">
            <input type="checkbox" bind:checked={styleBold} data-testid="ai-wb-style-bold" />
            <span>{t("ai.wb_ops.style_bold_label")}</span>
          </label>
          <div class="nk-wb-ai-field">
            <label class="nk-label" for="ai-wb-style-bg">{t("ai.wb_ops.style_bg_label")}</label>
            <input
              id="ai-wb-style-bg"
              class="nk-input"
              type="text"
              bind:value={styleBgColor}
              data-testid="ai-wb-style-bg"
            />
          </div>
          <div class="nk-wb-ai-field">
            <label class="nk-label" for="ai-wb-style-numfmt">{t("ai.wb_ops.style_numfmt_label")}</label>
            <input
              id="ai-wb-style-numfmt"
              class="nk-input"
              type="text"
              bind:value={styleNumberFormat}
              data-testid="ai-wb-style-numfmt"
            />
          </div>
        </div>
      {:else if opKind === "create_sheet"}
        <div class="nk-wb-ai-field">
          <label class="nk-label" for="ai-wb-new-sheet-input">{t("ai.wb_ops.new_sheet_label")}</label>
          <input
            id="ai-wb-new-sheet-input"
            class="nk-input"
            type="text"
            bind:value={newSheetName}
            placeholder={t("ai.wb_ops.new_sheet_placeholder")}
            data-testid="ai-wb-new-sheet-input"
          />
        </div>
      {/if}

      <div class="nk-row nk-wb-ai-actions">
        <button
          type="button"
          class="nk-button nk-button-primary"
          disabled={busy}
          data-testid="ai-wb-preview-btn"
          onclick={() => void previewOps()}
        >
          {busy ? t("ai.wb_ops.previewing") : t("ai.wb_ops.preview_btn")}
        </button>
      </div>
    {/if}
  </div>

  <!-- Section 2: Preview Diff, Version Conflict Recovery & Commit -->
  {#if opPlan}
    <div class="nk-wb-ai-section" data-testid="ai-wb-plan-card">
      <h4 class="nk-wb-ai-subheading">{t("ai.wb_ops.preview_heading")}</h4>
      <div class="nk-row nk-wb-ai-badges">
        <span class="nk-badge" data-testid="ai-wb-plan-uid">{opPlan.op_plan_uid}</span>
        <span
          class="nk-badge"
          class:nk-badge-ok={opPlan.status === "committed"}
          data-testid="ai-wb-plan-status"
        >
          {t(opPlanStatusI18nKey(opPlan.status))}
        </span>
        <span class="nk-badge" data-testid="ai-wb-bound-version">
          {t("ai.wb_ops.bound_version", { version: opPlan.bound_version })}
        </span>
        {#if opPlan.applied_version != null}
          <span class="nk-badge nk-badge-ok" data-testid="ai-wb-applied-version">
            {t("ai.wb_ops.applied_version", { version: opPlan.applied_version })}
          </span>
        {/if}
        {#if lastCommit?.readback_verified || opPlan.readback_verified}
          <span class="nk-badge nk-badge-ok" data-testid="ai-wb-readback-badge">
            {t("ai.wb_ops.readback_verified")}
          </span>
        {/if}
        {#if lastCommit?.untouched_verified}
          <span class="nk-badge nk-badge-ok" data-testid="ai-wb-untouched-badge">
            {t("ai.wb_ops.untouched_verified")}
          </span>
        {/if}
        {#if lastRecalcJob}
          <span class="nk-badge nk-badge-ok" data-testid="ai-wb-recalc-badge">
            {t("ai.wb_ops.recalc_status", { status: lastRecalcJob.status })}
          </span>
        {/if}
      </div>

      {#if conflictInfo || opPlan.is_stale}
        <div class="nk-wb-ai-conflict" role="alert" data-testid="ai-wb-conflict-banner">
          <strong>{t("ai.wb_ops.conflict_title")}</strong>
          <p class="nk-wb-ai-conflict-text">
            {t("ai.wb_ops.conflict_desc", {
              bound: conflictInfo?.boundVersion ?? opPlan.bound_version,
              current: conflictInfo?.currentVersion ?? opPlan.current_version,
            })}
          </p>
        </div>
      {/if}

      {#if opPlan.status === "preview" && canWrite}
        <div class="nk-row nk-wb-ai-actions">
          <button
            type="button"
            class="nk-button nk-button-primary"
            disabled={busy}
            data-testid="ai-wb-commit-btn"
            onclick={() => void commitOps()}
          >
            {busy ? t("ai.wb_ops.committing") : t("ai.wb_ops.commit_btn")}
          </button>
          <button
            type="button"
            class="nk-button"
            disabled={busy}
            data-testid="ai-wb-repreview-btn"
            onclick={() => void repreviewOps()}
          >
            {t("ai.wb_ops.repreview_btn")}
          </button>
          <button
            type="button"
            class="nk-button"
            disabled={busy}
            data-testid="ai-wb-reset-btn"
            onclick={resetPlan}
          >
            {t("ai.wb_ops.reset_btn")}
          </button>
        </div>
      {/if}

      {#if opPlan.diffs.length > 0}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div
          class="nk-wb-ai-table-wrap"
          role="region"
          aria-label={t("ai.wb_ops.diffs_region")}
          tabindex="0"
        >
          <table class="nk-wb-ai-table" data-testid="ai-wb-diffs-table">
            <thead>
              <tr>
                <th>{t("ai.wb_ops.col_cell")}</th>
                <th>{t("ai.wb_ops.col_op")}</th>
                <th>{t("ai.wb_ops.col_before")}</th>
                <th>{t("ai.wb_ops.col_after")}</th>
              </tr>
            </thead>
            <tbody>
              {#each opPlan.diffs as diff, idx (`${diff.sheet_uid}:${diff.cell_ref}:${idx}`)}
                <tr data-testid={`ai-wb-diff-${diff.cell_ref}`}>
                  <td><code>{diff.cell_ref}</code></td>
                  <td>{diff.op_kind}</td>
                  <td>{diff.before_display || diff.before_input || "—"}</td>
                  <td>
                    {diff.after_input ?? diff.after_number_format ?? (diff.after_style ? JSON.stringify(diff.after_style) : "—")}
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </div>
  {/if}

  <!-- Section 3: Headless XLSX/PDF Export & Readback Verification -->
  <div class="nk-wb-ai-section" data-testid="ai-wb-export-section">
    <h4 class="nk-wb-ai-subheading">{t("ai.wb_ops.export_heading")}</h4>
    <div class="nk-row nk-wb-ai-controls">
      <div class="nk-wb-ai-field nk-wb-ai-fmt-field">
        <label class="nk-label" for="ai-wb-export-format-select">
          {t("ai.wb_ops.export_format_label")}
        </label>
        <select
          id="ai-wb-export-format-select"
          class="nk-input"
          bind:value={exportFormat}
          data-testid="ai-wb-export-format-select"
        >
          <option value="xlsx">{t("ai.wb_ops.fmt.xlsx")}</option>
          <option value="pdf">{t("ai.wb_ops.fmt.pdf")}</option>
        </select>
      </div>

      <button
        type="button"
        class="nk-button"
        disabled={exportBusy}
        data-testid="ai-wb-export-btn"
        onclick={() => void runHeadlessExport()}
      >
        {exportBusy ? t("ai.wb_ops.exporting") : t("ai.wb_ops.export_btn")}
      </button>
    </div>

    {#if exportReceipt}
      <div class="nk-wb-ai-receipt" data-testid="ai-wb-export-receipt" aria-live="polite">
        <div class="nk-row nk-wb-ai-badges">
          <span class="nk-badge nk-badge-ok" data-testid="ai-wb-export-verified">
            {exportReceipt.readback_verified
              ? t("ai.wb_ops.export_readback_ok")
              : t("ai.wb_ops.export_readback_pending")}
          </span>
          <span class="nk-badge" data-testid="ai-wb-export-meta">
            {t("ai.wb_ops.export_summary", {
              filename: exportReceipt.filename,
              bytes: exportReceipt.byte_len,
              sheets: exportReceipt.inspected_sheet_count,
              formulas: exportReceipt.inspected_formula_count,
            })}
          </span>
        </div>
      </div>
    {/if}
  </div>
</section>

<style>
  .nk-wb-ai-panel {
    margin-bottom: 0.75rem;
    border: 1px solid var(--nk-border, #d0d7de);
    display: flex;
    flex-direction: column;
    gap: 0.85rem;
  }
  .nk-wb-ai-header {
    justify-content: space-between;
    align-items: flex-start;
    gap: 0.75rem;
    flex-wrap: wrap;
  }
  .nk-wb-ai-heading {
    margin: 0;
    font-size: 1.05rem;
  }
  .nk-wb-ai-subheading {
    margin: 0 0 0.25rem 0;
    font-size: 0.95rem;
  }
  .nk-wb-ai-sub,
  .nk-wb-ai-note {
    margin: 0.2rem 0 0 0;
    font-size: 0.85rem;
  }
  .nk-wb-ai-section {
    border-top: 1px solid var(--nk-border, #e5e7eb);
    padding-top: 0.7rem;
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
  }
  .nk-wb-ai-controls {
    gap: 0.65rem;
    flex-wrap: wrap;
    align-items: flex-end;
  }
  .nk-wb-ai-field {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    min-width: 10.5rem;
    flex: 1 1 10.5rem;
  }
  .nk-wb-ai-fmt-field {
    max-width: 8rem;
    min-width: 6.5rem;
    flex: 0 1 7.5rem;
  }
  .nk-wb-ai-textarea {
    width: 100%;
    box-sizing: border-box;
    resize: vertical;
  }
  .nk-wb-ai-actions,
  .nk-wb-ai-badges {
    gap: 0.5rem;
    flex-wrap: wrap;
    align-items: center;
  }
  .nk-wb-ai-check {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    font-size: 0.85rem;
    cursor: pointer;
  }
  .nk-wb-ai-notice {
    margin: 0;
    padding: 0.45rem 0.65rem;
    border-radius: 0.375rem;
    background: #ecfdf5;
    color: #065f46;
    font-size: 0.85rem;
  }
  .nk-wb-ai-conflict {
    padding: 0.6rem 0.75rem;
    border-radius: 0.375rem;
    background: #fef3c7;
    color: #92400e;
    border: 1px solid #f59e0b;
    font-size: 0.85rem;
  }
  .nk-wb-ai-conflict-text {
    margin: 0.25rem 0 0 0;
  }
  .nk-wb-ai-receipt {
    padding: 0.5rem 0.65rem;
    border-radius: 0.375rem;
    background: var(--nk-surface-subtle, #f8fafc);
    border: 1px solid var(--nk-border, #e2e8f0);
  }
  .nk-badge {
    display: inline-flex;
    align-items: center;
    padding: 0.15rem 0.5rem;
    border-radius: 999px;
    font-size: 0.78rem;
    font-weight: 600;
    background: #e2e8f0;
    color: #1e293b;
  }
  .nk-badge-ok {
    background: #dcfce7;
    color: #166534;
  }
  .nk-wb-ai-table-wrap {
    overflow-x: auto;
    max-width: 100%;
    border: 1px solid var(--nk-border, #e2e8f0);
    border-radius: 0.375rem;
    background: var(--nk-surface, #ffffff);
  }
  .nk-wb-ai-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.83rem;
  }
  .nk-wb-ai-table th,
  .nk-wb-ai-table td {
    text-align: left;
    padding: 0.45rem 0.6rem;
    border-bottom: 1px solid var(--nk-border, #e2e8f0);
    vertical-align: top;
  }
</style>

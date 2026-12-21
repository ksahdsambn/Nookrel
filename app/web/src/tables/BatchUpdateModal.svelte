<!--
  T070: Frozen-Snapshot Batch Update Modal.
  Supports scope selection (`current_page`, `selected`, `all_filtered`), frozen target
  diff preview, per-row version/permission-checked commit, CSV error download, and
  retry-failed-only execution.
  Zero hardcoded UI strings: every label resolves through `ft(...)`.
-->
<script lang="ts">
  import { apiRequest, type ApiError } from "../api/client";
  import type {
    BatchJobPayload,
    FieldDef,
    FilterGroup,
    Translator,
  } from "./types";

  const READONLY_FIELD_TYPES = new Set([
    "auto_number",
    "created_at",
    "created_by",
    "updated_at",
    "updated_by",
    "lookup",
    "rollup",
    "formula",
  ]);

  const CURRENCY_CODES = ["CNY", "USD", "EUR", "JPY"] as const;

  interface SelectOption {
    id: string;
    label: string;
  }

  let {
    ft,
    open = false,
    projectUid,
    tableUid,
    fields,
    currentPageRecordUids,
    selectedRecordUids,
    activeViewUid = null,
    activeFilter = null,
    totalMatched = null,
    onClose,
    onCompleted,
  }: {
    ft: Translator;
    open?: boolean;
    projectUid: string;
    tableUid: string;
    fields: FieldDef[];
    currentPageRecordUids: string[];
    selectedRecordUids: string[];
    activeViewUid?: string | null;
    activeFilter?: FilterGroup | null;
    totalMatched?: number | null;
    onClose: () => void;
    onCompleted?: () => void;
  } = $props();

  let scope = $state<"current_page" | "selected" | "all_filtered">("current_page");
  let targetFieldUid = $state("");
  let patchValueText = $state("");
  let patchCurrencyCode = $state("CNY");
  let patchMultiValues = $state<string[]>([]);
  let clearField = $state(false);
  let acceptLatestConflicts = $state(true);

  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let job = $state<BatchJobPayload | null>(null);

  let lastOpen = false;
  let lastTableUid = "";

  const writableFields = $derived(
    fields.filter((f) => !READONLY_FIELD_TYPES.has(f.field_type)),
  );

  const fieldByUid = $derived.by(() => {
    const map = new Map<string, FieldDef>();
    for (const f of fields) {
      map.set(f.field_uid, f);
    }
    return map;
  });

  const selectedField = $derived(
    writableFields.find((f) => f.field_uid === targetFieldUid) ?? null,
  );

  const selectedFieldOptions = $derived(
    selectedField ? getFieldOptions(selectedField) : [],
  );

  function getFieldOptions(field: FieldDef): SelectOption[] {
    const raw = field.config?.options;
    if (!Array.isArray(raw)) return [];
    const out: SelectOption[] = [];
    for (const item of raw) {
      if (item && typeof item === "object" && !Array.isArray(item)) {
        const obj = item as Record<string, unknown>;
        if (typeof obj.id === "string" && typeof obj.label === "string") {
          out.push({ id: obj.id, label: obj.label });
        }
      }
    }
    return out;
  }

  function getDefaultCurrency(field: FieldDef): string {
    const raw = field.config?.default_currency;
    return typeof raw === "string" && raw.trim() !== "" ? raw.trim().toUpperCase() : "CNY";
  }

  function hasFilterConditions(group: FilterGroup | null | undefined): boolean {
    if (!group || !Array.isArray(group.nodes)) return false;
    for (const node of group.nodes) {
      if (node.kind === "condition") return true;
      if (hasFilterConditions(node)) return true;
    }
    return false;
  }

  function unwrapBatchJob(raw: BatchJobPayload | { job?: BatchJobPayload }): BatchJobPayload {
    if (raw && typeof raw === "object" && "job" in raw && raw.job && typeof raw.job === "object") {
      return raw.job;
    }
    return raw as BatchJobPayload;
  }

  function resetValueDraftForField(field: FieldDef | null): void {
    clearField = false;
    patchMultiValues = [];
    if (!field) {
      patchValueText = "";
      patchCurrencyCode = "CNY";
      return;
    }
    if (field.field_type === "checkbox") {
      patchValueText = "true";
    } else if (field.field_type === "currency") {
      patchValueText = "";
      patchCurrencyCode = getDefaultCurrency(field);
    } else {
      patchValueText = "";
    }
  }

  $effect(() => {
    const currentOpen = open;
    const currentTable = tableUid;
    if (currentTable !== lastTableUid) {
      lastTableUid = currentTable;
      job = null;
      errorMsg = null;
      targetFieldUid = "";
      scope = "current_page";
    }
    if (!currentOpen && lastOpen) {
      job = null;
      errorMsg = null;
      busy = false;
    }
    if (currentOpen && !lastOpen) {
      errorMsg = null;
      if (scope === "selected" && selectedRecordUids.length === 0) {
        scope = "current_page";
      }
    }
    lastOpen = currentOpen;
  });

  $effect(() => {
    if (writableFields.length === 0) {
      if (targetFieldUid !== "") {
        targetFieldUid = "";
      }
      return;
    }
    if (!targetFieldUid || !writableFields.some((f) => f.field_uid === targetFieldUid)) {
      const next = writableFields[0]!;
      targetFieldUid = next.field_uid;
      resetValueDraftForField(next);
    }
  });

  $effect(() => {
    if (scope === "selected" && selectedRecordUids.length === 0) {
      scope = "current_page";
    }
  });

  function handleTargetFieldChange(event: Event): void {
    const nextUid = (event.currentTarget as HTMLSelectElement).value;
    targetFieldUid = nextUid;
    const nextField = writableFields.find((f) => f.field_uid === nextUid) ?? null;
    resetValueDraftForField(nextField);
  }

  function toggleMultiOption(optionId: string, event: Event): void {
    const checked = (event.currentTarget as HTMLInputElement).checked;
    if (checked) {
      if (!patchMultiValues.includes(optionId)) {
        patchMultiValues = [...patchMultiValues, optionId];
      }
    } else {
      patchMultiValues = patchMultiValues.filter((id) => id !== optionId);
    }
  }

  function handleWindowKeyDown(event: KeyboardEvent): void {
    if (open && event.key === "Escape" && !busy) {
      event.preventDefault();
      onClose();
    }
  }

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      const apiErr = err as ApiError;
      const translated = ft(apiErr.message_id);
      if (translated !== apiErr.message_id) {
        return translated;
      }
      const detail = typeof apiErr.message === "string" ? apiErr.message.trim() : "";
      if (detail) {
        return ft("tables.validation.failed", { detail });
      }
      return translated;
    }
    return ft("system.error.internal");
  }

  function formatJobStatus(status: string): string {
    const key = `tables.batch.status.${status}`;
    const label = ft(key);
    return label === key ? status : label;
  }

  function formatItemStatus(status: string): string {
    const key = `tables.batch.item_status.${status}`;
    const label = ft(key);
    return label === key ? status : label;
  }

  function formatDiffValue(fieldUid: string, val: unknown): string {
    if (val === null || val === undefined || val === "") {
      return ft("tables.query.group_empty_value");
    }
    const field = fieldByUid.get(fieldUid);
    if (field?.field_type === "checkbox" || typeof val === "boolean") {
      return val === true || val === "true" ? ft("tables.bool.yes") : ft("tables.bool.no");
    }
    if (field && (field.field_type === "single_select" || field.field_type === "status")) {
      const id = String(val);
      const match = getFieldOptions(field).find((o) => o.id === id);
      return match ? match.label : id;
    }
    if (field?.field_type === "multi_select" && Array.isArray(val)) {
      const opts = getFieldOptions(field);
      const map = new Map(opts.map((o) => [o.id, o.label]));
      return val.map((item) => map.get(String(item)) ?? String(item)).join(", ");
    }
    if (typeof val === "object" && !Array.isArray(val)) {
      const obj = val as Record<string, unknown>;
      if ("amount" in obj && "currency" in obj) {
        return `${String(obj.currency)} ${String(obj.amount)}`;
      }
      return JSON.stringify(val);
    }
    return String(val);
  }

  function buildCoercedValue(field: FieldDef | null): unknown {
    if (clearField) return null;
    if (!field) return patchValueText;
    if (field.field_type === "checkbox") {
      return patchValueText === "true";
    }
    if (field.field_type === "multi_select") {
      return patchMultiValues.length > 0 ? [...patchMultiValues] : null;
    }
    if (field.field_type === "currency") {
      const trimmed = patchValueText.trim();
      if (trimmed === "") return null;
      return { amount: trimmed, currency: patchCurrencyCode || getDefaultCurrency(field) };
    }
    if (field.field_type === "integer") {
      const trimmed = patchValueText.trim();
      if (trimmed === "") return null;
      const parsed = Number.parseInt(trimmed, 10);
      return Number.isNaN(parsed) ? trimmed : parsed;
    }
    if (field.field_type === "decimal" || field.field_type === "percent") {
      const trimmed = patchValueText.trim();
      if (trimmed === "") return null;
      const parsed = Number.parseFloat(trimmed);
      return Number.isFinite(parsed) ? parsed : trimmed;
    }
    if (field.field_type === "single_select" || field.field_type === "status") {
      const trimmed = patchValueText.trim();
      return trimmed === "" ? null : trimmed;
    }
    if (field.field_type === "date") {
      const trimmed = patchValueText.trim();
      return trimmed === "" ? null : trimmed;
    }
    return patchValueText;
  }

  async function runPreview(): Promise<void> {
    if (!targetFieldUid) return;
    busy = true;
    errorMsg = null;
    try {
      const coerced = buildCoercedValue(selectedField);
      let scopePayload: Record<string, unknown>;
      if (scope === "current_page") {
        scopePayload = { scope: "current_page", record_uids: currentPageRecordUids };
      } else if (scope === "selected") {
        scopePayload = { scope: "selected", record_uids: selectedRecordUids };
      } else {
        scopePayload = { scope: "all_filtered" };
        if (activeFilter && hasFilterConditions(activeFilter)) {
          scopePayload.filter = activeFilter;
        }
        if (activeViewUid) {
          scopePayload.view_uid = activeViewUid;
        }
      }
      const body: Record<string, unknown> = {
        scope: scopePayload,
        patch_values: { [targetFieldUid]: coerced },
      };

      const raw = await apiRequest<BatchJobPayload | { job?: BatchJobPayload }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/batch-jobs/preview`,
        {
          method: "POST",
          csrf: true,
          body,
        },
      );
      job = unwrapBatchJob(raw);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function commitJob(): Promise<void> {
    if (!job) return;
    busy = true;
    errorMsg = null;
    try {
      const raw = await apiRequest<BatchJobPayload | { job?: BatchJobPayload }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/batch-jobs/${encodeURIComponent(job.job_uid)}/commit`,
        {
          method: "POST",
          csrf: true,
          body: {},
        },
      );
      job = unwrapBatchJob(raw);
      onCompleted?.();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function retryFailedOnly(): Promise<void> {
    if (!job) return;
    busy = true;
    errorMsg = null;
    try {
      const raw = await apiRequest<BatchJobPayload | { job?: BatchJobPayload }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/batch-jobs/${encodeURIComponent(job.job_uid)}/retry-failed`,
        {
          method: "POST",
          csrf: true,
          body: {
            accept_latest_version_for_conflicts: acceptLatestConflicts,
          },
        },
      );
      job = unwrapBatchJob(raw);
      onCompleted?.();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  function resetJob(): void {
    job = null;
    errorMsg = null;
  }

  function errorCsvHref(jobUid: string): string {
    return `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/batch-jobs/${encodeURIComponent(jobUid)}/errors.csv`;
  }
</script>

<svelte:window onkeydown={handleWindowKeyDown} />

{#if open}
  <div class="nk-modal-backdrop" role="presentation">
    <div
      class="nk-modal"
      role="dialog"
      aria-modal="true"
      aria-labelledby="nk-batch-modal-title"
      data-testid="batch-update-modal"
    >
      <header class="nk-modal-header">
        <h3 id="nk-batch-modal-title" class="nk-modal-title">{ft("tables.batch.title")}</h3>
        <button
          type="button"
          class="nk-button"
          disabled={busy}
          onclick={onClose}
          data-testid="batch-close-btn"
        >
          {ft("tables.detail.close")}
        </button>
      </header>

      {#if errorMsg}
        <div class="nk-alert-error" role="alert" data-testid="batch-error-alert">{errorMsg}</div>
      {/if}

      {#if !job}
        <div class="nk-field">
          <label for="batch-scope">{ft("tables.batch.scope_label")}</label>
          <select
            id="batch-scope"
            class="nk-input"
            bind:value={scope}
            data-testid="batch-scope-select"
          >
            <option value="current_page">
              {ft("tables.batch.scope.current_page", { count: currentPageRecordUids.length })}
            </option>
            <option value="selected" disabled={selectedRecordUids.length === 0}>
              {ft("tables.batch.scope.selected", { count: selectedRecordUids.length })}
            </option>
            <option value="all_filtered">
              {totalMatched !== null
                ? ft("tables.batch.scope.all_filtered_count", { count: totalMatched })
                : ft("tables.batch.scope.all_filtered")}
            </option>
          </select>
        </div>

        <div class="nk-field">
          <label for="batch-field">{ft("tables.batch.field_label")}</label>
          <select
            id="batch-field"
            class="nk-input"
            value={targetFieldUid}
            onchange={handleTargetFieldChange}
            data-testid="batch-field-select"
          >
            {#each writableFields as f (f.field_uid)}
              <option value={f.field_uid}>{f.name}</option>
            {/each}
          </select>
        </div>

        <div class="nk-field">
          <label for="batch-value">{ft("tables.batch.value_label")}</label>
          {#if selectedField && (selectedField.field_type === "single_select" || selectedField.field_type === "status") && selectedFieldOptions.length > 0}
            <select
              id="batch-value"
              class="nk-input"
              disabled={clearField}
              bind:value={patchValueText}
              data-testid="batch-value-input"
            >
              <option value="">{ft("tables.select.none")}</option>
              {#each selectedFieldOptions as opt (opt.id)}
                <option value={opt.id}>{opt.label}</option>
              {/each}
            </select>
          {:else if selectedField?.field_type === "multi_select" && selectedFieldOptions.length > 0}
            <div class="nk-multi-options" data-testid="batch-value-multi">
              {#each selectedFieldOptions as opt (opt.id)}
                <label class="nk-checkbox-line">
                  <input
                    type="checkbox"
                    disabled={clearField}
                    checked={patchMultiValues.includes(opt.id)}
                    onchange={(e) => toggleMultiOption(opt.id, e)}
                    data-testid={`batch-multi-opt-${opt.id}`}
                  />
                  <span>{opt.label}</span>
                </label>
              {/each}
            </div>
          {:else if selectedField?.field_type === "checkbox"}
            <select
              id="batch-value"
              class="nk-input"
              disabled={clearField}
              bind:value={patchValueText}
              data-testid="batch-value-input"
            >
              <option value="true">{ft("tables.bool.yes")}</option>
              <option value="false">{ft("tables.bool.no")}</option>
            </select>
          {:else if selectedField?.field_type === "currency"}
            <div class="nk-currency-row">
              <input
                id="batch-value"
                class="nk-input"
                type="text"
                disabled={clearField}
                bind:value={patchValueText}
                aria-label={ft("tables.currency.amount_label")}
                placeholder={ft("tables.batch.value_placeholder")}
                data-testid="batch-value-input"
              />
              <select
                class="nk-input nk-currency-select"
                disabled={clearField}
                bind:value={patchCurrencyCode}
                aria-label={ft("tables.currency.code_label")}
                data-testid="batch-currency-select"
              >
                {#each CURRENCY_CODES as code (code)}
                  <option value={code}>{code}</option>
                {/each}
              </select>
            </div>
          {:else if selectedField?.field_type === "date"}
            <input
              id="batch-value"
              class="nk-input"
              type="date"
              disabled={clearField}
              bind:value={patchValueText}
              data-testid="batch-value-input"
            />
          {:else if selectedField?.field_type === "integer"}
            <input
              id="batch-value"
              class="nk-input"
              type="number"
              step="1"
              disabled={clearField}
              bind:value={patchValueText}
              placeholder={ft("tables.batch.value_placeholder")}
              data-testid="batch-value-input"
            />
          {:else if selectedField?.field_type === "decimal" || selectedField?.field_type === "percent"}
            <input
              id="batch-value"
              class="nk-input"
              type="number"
              step="any"
              disabled={clearField}
              bind:value={patchValueText}
              placeholder={ft("tables.batch.value_placeholder")}
              data-testid="batch-value-input"
            />
          {:else}
            <input
              id="batch-value"
              class="nk-input"
              type="text"
              disabled={clearField}
              bind:value={patchValueText}
              placeholder={ft("tables.batch.value_placeholder")}
              data-testid="batch-value-input"
            />
          {/if}
          <label class="nk-checkbox-line">
            <input
              type="checkbox"
              bind:checked={clearField}
              data-testid="batch-clear-checkbox"
            />
            <span>{ft("tables.batch.clear_value")}</span>
          </label>
        </div>

        <div class="nk-modal-footer">
          <button
            type="button"
            class="nk-button nk-button-primary"
            disabled={busy || !targetFieldUid}
            onclick={runPreview}
            data-testid="batch-preview-btn"
          >
            {ft("tables.batch.preview_btn")}
          </button>
        </div>
      {:else}
        <div
          class="nk-batch-summary"
          data-testid="batch-summary"
          data-total={job.total_count}
          data-succeeded={job.succeeded_count}
          data-failed={job.failed_count}
        >
          <strong data-testid="batch-job-status">{formatJobStatus(job.status)}</strong>
          <span data-testid="batch-counts">
            {ft("tables.batch.counts", {
              total: job.total_count,
              succeeded: job.succeeded_count,
              failed: job.failed_count,
            })}
          </span>
        </div>

        <p class="nk-muted nk-frozen-notice" data-testid="batch-frozen-notice">
          {ft("tables.batch.frozen_notice")}
        </p>

        <div class="nk-table-scroll">
          <table class="nk-diff-table" data-testid="batch-diff-table">
            <thead>
              <tr>
                <th>{ft("tables.batch.col_record")}</th>
                <th>{ft("tables.batch.col_version")}</th>
                <th>{ft("tables.batch.col_diff")}</th>
                <th>{ft("tables.batch.col_status")}</th>
              </tr>
            </thead>
            <tbody>
              {#each job.items as item (item.record_uid)}
                <tr
                  data-testid={`batch-item-row-${item.record_uid}`}
                  data-status={item.status}
                >
                  <td class="nk-mono-cell">{item.record_uid}</td>
                  <td data-testid={`batch-item-version-${item.record_uid}`}>
                    {ft("tables.detail.version_label", { version: item.expected_version })}
                  </td>
                  <td data-testid={`batch-item-diff-${item.record_uid}`}>
                    {#each item.diffs as d (d.field_uid)}
                      <div>
                        {`${formatDiffValue(d.field_uid, d.before)} → ${formatDiffValue(d.field_uid, d.after)}`}
                      </div>
                    {/each}
                  </td>
                  <td data-testid={`batch-item-status-${item.record_uid}`}>
                    <span>{formatItemStatus(item.status)}</span>
                    {#if item.error_code}
                      <div class="nk-error-text">
                        <code data-testid={`batch-item-error-code-${item.record_uid}`}>
                          {item.error_code}
                        </code>
                      </div>
                    {/if}
                    {#if item.error_message && item.error_message !== item.error_code}
                      <div class="nk-error-text">{item.error_message}</div>
                    {/if}
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>

        <div class="nk-modal-footer">
          {#if job.status === "previewed"}
            <button
              type="button"
              class="nk-button nk-button-primary"
              disabled={busy}
              onclick={commitJob}
              data-testid="batch-commit-btn"
            >
              {ft("tables.batch.commit_btn")}
            </button>
          {/if}

          {#if job.failed_count > 0}
            <a
              class="nk-button nk-link-btn"
              href={errorCsvHref(job.job_uid)}
              download={`${job.job_uid}-errors.csv`}
              data-testid="batch-download-errors-csv"
            >
              {ft("tables.batch.download_errors_csv")}
            </a>

            <label class="nk-checkbox-line">
              <input
                type="checkbox"
                bind:checked={acceptLatestConflicts}
                data-testid="batch-accept-latest-checkbox"
              />
              <span>{ft("tables.batch.accept_latest_conflicts")}</span>
            </label>

            <button
              type="button"
              class="nk-button nk-button-primary"
              disabled={busy}
              onclick={retryFailedOnly}
              data-testid="batch-retry-failed-btn"
            >
              {ft("tables.batch.retry_failed_btn", { count: job.failed_count })}
            </button>
          {/if}

          <button
            type="button"
            class="nk-button"
            disabled={busy}
            onclick={resetJob}
            data-testid="batch-reset-btn"
          >
            {ft("tables.batch.reset_btn")}
          </button>
        </div>
      {/if}
    </div>
  </div>
{/if}

<style>
  .nk-modal-backdrop {
    position: fixed;
    inset: 0;
    background: rgba(15, 23, 42, 0.45);
    display: grid;
    place-items: center;
    z-index: 50;
    padding: var(--nk-space-md, 1rem);
  }
  .nk-modal {
    width: min(50rem, 100%);
    max-height: 85vh;
    overflow-y: auto;
    background: var(--nk-surface, #ffffff);
    color: var(--nk-text, #0f172a);
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: var(--nk-radius, 8px);
    padding: var(--nk-space-lg, 1.5rem);
    display: flex;
    flex-direction: column;
    gap: var(--nk-space-md, 1rem);
  }
  .nk-modal-title {
    margin: 0;
    font-size: 1.1rem;
  }
  .nk-modal-header,
  .nk-modal-footer,
  .nk-batch-summary {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    align-items: center;
    gap: var(--nk-space-sm, 0.5rem);
  }
  .nk-frozen-notice {
    margin: 0;
  }
  .nk-currency-row {
    display: flex;
    gap: var(--nk-space-xs, 0.25rem);
    align-items: center;
  }
  .nk-currency-select {
    width: auto;
    min-width: 5.5rem;
  }
  .nk-multi-options {
    display: flex;
    flex-wrap: wrap;
    gap: var(--nk-space-sm, 0.5rem);
    padding: var(--nk-space-xs, 0.25rem) 0;
  }
  .nk-table-scroll {
    max-height: 20rem;
    overflow: auto;
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: var(--nk-radius, 8px);
  }
  .nk-diff-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.875rem;
  }
  .nk-diff-table th,
  .nk-diff-table td {
    padding: var(--nk-space-xs, 0.25rem) var(--nk-space-sm, 0.5rem);
    border-bottom: 1px solid var(--nk-border, #cbd5e1);
    text-align: left;
    vertical-align: top;
  }
  .nk-mono-cell {
    font-family: var(--nk-font-mono, monospace);
    font-size: 0.8rem;
    word-break: break-all;
  }
  .nk-checkbox-line {
    display: inline-flex;
    align-items: center;
    gap: var(--nk-space-xs, 0.25rem);
    font-weight: 400;
  }
  .nk-link-btn {
    text-decoration: none;
    display: inline-flex;
    align-items: center;
  }
  .nk-error-text {
    color: var(--nk-danger, #b91c1c);
    font-size: 0.82rem;
    margin-top: 0.15rem;
  }
</style>

<script lang="ts">
  import { apiRequest, type ApiError } from "../api/client";
  import type { MessageParams } from "../i18n/index";
  import type { FieldDef, FilterGroup, GroupLevelSpec, SortSpec } from "../tables/types";
  import {
    aggregatableTableFields,
    batchErrorsCsvUrl,
    batchStatusI18nKey,
    buildAiQueryPayload,
    buildBatchPreviewPayload,
    buildRetryPayload,
    editableTableFields,
    formatCurrencyBreakdown,
    formatRecordCellPreview,
    parsePatchValueForField,
    rowStatusI18nKey,
    type AiTableBatchCommitResponse,
    type AiTableBatchDetail,
    type AiTableBatchPreviewResponse,
    type AiTableBatchRetryResponse,
    type AiTableBatchScope,
    type AiTableQueryResponse,
  } from "./tableOpsHelpers";

  type Translator = (id: string, params?: MessageParams) => string;

  let {
    t,
    projectUid,
    tableUid,
    tableName,
    fields,
    canWrite = true,
    activeViewUid = null,
    activeFilter = null,
    activeSorts = [],
    activeGroups = [],
    currentPageRecordUids = [],
    selectedRecordUids = [],
    onClose,
    onMutated,
  }: {
    t: Translator;
    projectUid: string;
    tableUid: string;
    tableName: string;
    fields: FieldDef[];
    canWrite?: boolean;
    activeViewUid?: string | null;
    activeFilter?: FilterGroup | null;
    activeSorts?: SortSpec[];
    activeGroups?: GroupLevelSpec[];
    currentPageRecordUids?: string[];
    selectedRecordUids?: string[];
    onClose?: () => void;
    onMutated?: () => void;
  } = $props();

  const editableFields = $derived(editableTableFields(fields));
  const aggFields = $derived(aggregatableTableFields(fields));
  const primaryField = $derived(fields.find((f) => f.is_primary) ?? fields[0] ?? null);

  let searchQuery = $state("");
  let selectedAggFieldUids = $state<string[]>([]);
  let queryBusy = $state(false);
  let queryError = $state<string | null>(null);
  let queryResult = $state<AiTableQueryResponse | null>(null);

  let scope = $state<AiTableBatchScope>("current_page");
  let patchFieldUid = $state("");
  let patchRawValue = $state<string | number>("");
  let patchCurrencyCode = $state("USD");
  let protectManualValues = $state(true);

  let batchBusy = $state(false);
  let batchError = $state<string | null>(null);
  let batchNotice = $state<string | null>(null);
  let activeBatch = $state<AiTableBatchDetail | null>(null);

  let refreshVersionsOnRetry = $state(false);
  let rowOverrideValues = $state<Record<string, string>>({});
  let csvDownloadBusy = $state(false);
  let lastCsvDownloaded = $state(false);

  const selectedPatchField = $derived(
    editableFields.find((f) => f.field_uid === patchFieldUid) ?? editableFields[0] ?? null,
  );

  let lastTableUid = $state("");

  // Sync defaults whenever table or fields change
  $effect(() => {
    const uid = tableUid;
    if (uid !== lastTableUid) {
      lastTableUid = uid;
      queryResult = null;
      queryError = null;
      activeBatch = null;
      batchError = null;
      batchNotice = null;
      rowOverrideValues = {};
      lastCsvDownloaded = false;
      selectedAggFieldUids = aggFields.map((f) => f.field_uid);
      patchFieldUid = editableFields[0]?.field_uid ?? "";
      return;
    }
    if (selectedAggFieldUids.length === 0 && aggFields.length > 0) {
      selectedAggFieldUids = aggFields.map((f) => f.field_uid);
    }
    if (!patchFieldUid && editableFields.length > 0) {
      patchFieldUid = editableFields[0]?.field_uid ?? "";
    }
  });

  function fieldNameByUid(uid: string): string {
    return fields.find((f) => f.field_uid === uid)?.name ?? uid;
  }

  function toggleAggField(uid: string): void {
    if (selectedAggFieldUids.includes(uid)) {
      selectedAggFieldUids = selectedAggFieldUids.filter((id) => id !== uid);
    } else {
      selectedAggFieldUids = [...selectedAggFieldUids, uid];
    }
  }

  async function runAiQuery(): Promise<void> {
    queryBusy = true;
    queryError = null;
    try {
      const payload = buildAiQueryPayload({
        viewUid: activeViewUid,
        filter: activeFilter,
        sorts: activeSorts,
        groups: activeGroups,
        search: searchQuery,
        aggFieldUids:
          selectedAggFieldUids.length > 0
            ? selectedAggFieldUids
            : aggFields.map((f) => f.field_uid),
        limit: 100,
      });
      const res = await apiRequest<AiTableQueryResponse>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/tables/${encodeURIComponent(tableUid)}/query`,
        {
          method: "POST",
          csrf: true,
          body: payload,
        },
      );
      queryResult = res;
    } catch (err) {
      const apiErr = err as ApiError;
      queryError = apiErr.message || t("system.error.internal");
    } finally {
      queryBusy = false;
    }
  }

  async function previewBatchUpdate(): Promise<void> {
    const targetField = selectedPatchField;
    if (!targetField) {
      batchError = t("ai.table_ops.error.no_field");
      return;
    }
    batchBusy = true;
    batchError = null;
    batchNotice = null;
    lastCsvDownloaded = false;
    try {
      const parsedValue = parsePatchValueForField(
        targetField,
        patchRawValue,
        patchCurrencyCode,
      );
      const payload = buildBatchPreviewPayload({
        scope,
        currentPageRecordUids,
        selectedRecordUids,
        viewUid: activeViewUid,
        filter: activeFilter,
        search: searchQuery,
        fieldPatches: { [targetField.field_uid]: parsedValue },
        protectManualValues,
      });
      const res = await apiRequest<AiTableBatchPreviewResponse>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/tables/${encodeURIComponent(tableUid)}/batch-update/preview`,
        {
          method: "POST",
          csrf: true,
          body: payload,
        },
      );
      activeBatch = res.batch;
      rowOverrideValues = {};
      batchNotice = t("ai.table_ops.preview_ready", { count: res.batch.total_rows });
    } catch (err) {
      const apiErr = err as ApiError;
      batchError = apiErr.message || t("system.error.internal");
    } finally {
      batchBusy = false;
    }
  }

  async function commitBatchUpdate(): Promise<void> {
    if (!activeBatch) return;
    batchBusy = true;
    batchError = null;
    batchNotice = null;
    try {
      const res = await apiRequest<AiTableBatchCommitResponse>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/tables/${encodeURIComponent(tableUid)}/batch-update/${encodeURIComponent(activeBatch.batch_uid)}/commit`,
        {
          method: "POST",
          csrf: true,
          body: { confirmed: true },
        },
      );
      activeBatch = res.batch;
      batchNotice = t("ai.table_ops.commit_done", {
        succeeded: res.batch.succeeded_count,
        failed: res.batch.failed_count,
        manual: res.batch.manual_protected_count,
      });
      onMutated?.();
    } catch (err) {
      const apiErr = err as ApiError;
      batchError = apiErr.message || t("system.error.internal");
    } finally {
      batchBusy = false;
    }
  }

  async function retryFailedRows(): Promise<void> {
    if (!activeBatch) return;
    batchBusy = true;
    batchError = null;
    batchNotice = null;
    try {
      const overrides: Record<string, Record<string, unknown>> = {};
      const targetField = selectedPatchField;
      if (targetField) {
        for (const [recUid, rawOverride] of Object.entries(rowOverrideValues)) {
          if (rawOverride.trim().length > 0) {
            overrides[recUid] = {
              [targetField.field_uid]: parsePatchValueForField(
                targetField,
                rawOverride,
                patchCurrencyCode,
              ),
            };
          }
        }
      }
      const payload = buildRetryPayload(refreshVersionsOnRetry, overrides);
      const res = await apiRequest<AiTableBatchRetryResponse>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/tables/${encodeURIComponent(tableUid)}/batch-update/${encodeURIComponent(activeBatch.batch_uid)}/retry-failed`,
        {
          method: "POST",
          csrf: true,
          body: payload,
        },
      );
      activeBatch = res.batch;
      rowOverrideValues = {};
      batchNotice = t("ai.table_ops.retry_done", {
        retried: res.retried_count,
        succeeded: res.batch.succeeded_count,
        failed: res.batch.failed_count,
      });
      onMutated?.();
    } catch (err) {
      const apiErr = err as ApiError;
      batchError = apiErr.message || t("system.error.internal");
    } finally {
      batchBusy = false;
    }
  }

  async function downloadErrorsCsv(): Promise<void> {
    if (!activeBatch) return;
    csvDownloadBusy = true;
    batchError = null;
    try {
      const url = batchErrorsCsvUrl(projectUid, tableUid, activeBatch.batch_uid);
      const resp = await fetch(url, { credentials: "same-origin" });
      if (!resp.ok) {
        batchError = `${resp.status} ${resp.statusText}`;
        return;
      }
      const csvText = await resp.text();
      if (typeof document !== "undefined" && typeof URL.createObjectURL === "function") {
        const blob = new Blob([csvText], { type: "text/csv;charset=utf-8" });
        const href = URL.createObjectURL(blob);
        const link = document.createElement("a");
        link.href = href;
        link.download = `${activeBatch.batch_uid}-errors.csv`;
        document.body.appendChild(link);
        link.click();
        link.remove();
        URL.revokeObjectURL(href);
      }
      lastCsvDownloaded = true;
    } catch (err) {
      batchError = err instanceof Error ? err.message : t("system.error.internal");
    } finally {
      csvDownloadBusy = false;
    }
  }

  function setRowOverride(recordUid: string, value: string): void {
    rowOverrideValues = {
      ...rowOverrideValues,
      [recordUid]: value,
    };
  }

  function resetBatchPreview(): void {
    activeBatch = null;
    batchError = null;
    batchNotice = null;
    rowOverrideValues = {};
    lastCsvDownloaded = false;
  }
</script>

<section
  class="nk-card nk-ai-ops-panel"
  data-testid="ai-table-ops-panel"
  aria-label={t("ai.table_ops.title")}
>
  <div class="nk-row nk-ai-ops-header">
    <div>
      <h2 class="nk-ai-ops-heading">{t("ai.table_ops.title")}</h2>
      <p class="nk-muted nk-ai-ops-sub">
        {t("ai.table_ops.subtitle", { table: tableName })}
      </p>
    </div>
    {#if onClose}
      <button
        type="button"
        class="nk-button"
        data-testid="ai-table-ops-close-btn"
        onclick={onClose}
      >
        {t("ai.table_ops.close")}
      </button>
    {/if}
  </div>

  <!-- Section 1: AI Conditional Query & Deterministic Engine Aggregation -->
  <div class="nk-ai-ops-section" data-testid="ai-table-ops-query-section">
    <h3 class="nk-ai-ops-subheading">{t("ai.table_ops.query_heading")}</h3>
    <p class="nk-muted nk-ai-ops-note">{t("ai.table_ops.query_note")}</p>

    <div class="nk-row nk-ai-ops-controls">
      <div class="nk-ai-ops-field">
        <label class="nk-label" for="ai-ops-search-input">
          {t("ai.table_ops.search_label")}
        </label>
        <input
          id="ai-ops-search-input"
          class="nk-input"
          type="text"
          bind:value={searchQuery}
          placeholder={t("ai.table_ops.search_placeholder")}
          data-testid="ai-ops-search-input"
        />
      </div>

      {#if aggFields.length > 0}
        <fieldset class="nk-ai-ops-agg-picker" data-testid="ai-ops-agg-fields">
          <legend class="nk-label">{t("ai.table_ops.agg_fields_label")}</legend>
          <div class="nk-row nk-ai-ops-chip-row">
            {#each aggFields as af (af.field_uid)}
              <label class="nk-ai-ops-check">
                <input
                  type="checkbox"
                  checked={selectedAggFieldUids.includes(af.field_uid)}
                  onchange={() => toggleAggField(af.field_uid)}
                />
                <span>{af.name}</span>
              </label>
            {/each}
          </div>
        </fieldset>
      {/if}

      <button
        type="button"
        class="nk-button nk-button-primary"
        disabled={queryBusy}
        data-testid="ai-ops-run-query-btn"
        onclick={() => void runAiQuery()}
      >
        {queryBusy ? t("ai.table_ops.query_running") : t("ai.table_ops.query_run_btn")}
      </button>
    </div>

    {#if queryError}
      <p class="nk-error" role="alert" data-testid="ai-ops-query-error">{queryError}</p>
    {/if}

    {#if queryResult}
      <div class="nk-ai-ops-result" data-testid="ai-ops-query-result" aria-live="polite">
        <div class="nk-row nk-ai-ops-badges">
          {#if queryResult.engine_computed}
            <span class="nk-badge nk-badge-ok" data-testid="ai-ops-engine-badge">
              {t("ai.table_ops.engine_computed_badge")}
            </span>
          {/if}
          <span class="nk-badge" data-testid="ai-ops-matched-count">
            {t("ai.table_ops.matched_count", { count: queryResult.total_matched })}
          </span>
          {#if queryResult.hidden_sensitive_count > 0}
            <span class="nk-badge nk-badge-warn" data-testid="ai-ops-sensitive-notice">
              {t("ai.table_ops.sensitive_redacted", { count: queryResult.hidden_sensitive_count })}
            </span>
          {/if}
        </div>

        {#if queryResult.currency_aggregates.length > 0}
          <div class="nk-ai-ops-agg-grid" data-testid="ai-ops-currency-aggregates">
            {#each queryResult.currency_aggregates as cagg (cagg.field_uid)}
              {@const entries = formatCurrencyBreakdown(cagg.sums_by_currency)}
              <div class="nk-ai-ops-agg-card" data-testid={`ai-ops-agg-card-${cagg.field_uid}`}>
                <div class="nk-ai-ops-agg-title">{cagg.field_name}</div>
                {#if entries.length === 0}
                  <span class="nk-muted">{t("ai.table_ops.no_currency_values")}</span>
                {:else}
                  <div class="nk-row nk-ai-ops-chip-row">
                    {#each entries as entry (entry.currency)}
                      <span
                        class="nk-badge nk-badge-currency"
                        data-testid={`ai-ops-currency-sum-${cagg.field_uid}-${entry.currency}`}
                      >
                        {entry.currency} {entry.amount}
                      </span>
                    {/each}
                  </div>
                {/if}
                {#if cagg.mixed_currencies}
                  <p class="nk-muted nk-ai-ops-mixed-note" data-testid={`ai-ops-mixed-${cagg.field_uid}`}>
                    {t("ai.table_ops.mixed_currency_note")}
                  </p>
                {:else if cagg.grand_total}
                  <p class="nk-muted nk-ai-ops-mixed-note" data-testid={`ai-ops-grand-${cagg.field_uid}`}>
                    {t("ai.table_ops.grand_total", {
                      currency: cagg.grand_total.currency,
                      amount: cagg.grand_total.amount,
                    })}
                  </p>
                {/if}
              </div>
            {/each}
          </div>
        {/if}

        {#if queryResult.records.length > 0}
          <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
          <div
            class="nk-ai-ops-table-wrap"
            role="region"
            aria-label={t("ai.table_ops.query_records_region")}
            tabindex="0"
          >
            <table class="nk-ai-ops-table" data-testid="ai-ops-query-records-table">
              <thead>
                <tr>
                  <th>{t("ai.table_ops.col_record_uid")}</th>
                  <th>{t("ai.table_ops.col_version")}</th>
                  {#if primaryField}
                    <th>{primaryField.name}</th>
                  {/if}
                </tr>
              </thead>
              <tbody>
                {#each queryResult.records as rec (rec.record_uid)}
                  <tr>
                    <td><code>{rec.record_uid}</code></td>
                    <td>v{rec.version}</td>
                    {#if primaryField}
                      <td>{formatRecordCellPreview(rec.values[primaryField.field_uid])}</td>
                    {/if}
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {:else}
          <p class="nk-muted">{t("ai.table_ops.query_empty")}</p>
        {/if}
      </div>
    {/if}
  </div>

  <!-- Section 2: AI Batch Update (Frozen Targets & Manual-Value Protection) -->
  <div class="nk-ai-ops-section" data-testid="ai-table-ops-batch-section">
    <h3 class="nk-ai-ops-subheading">{t("ai.table_ops.batch_heading")}</h3>
    <p class="nk-muted nk-ai-ops-note">{t("ai.table_ops.batch_note")}</p>

    {#if !canWrite}
      <p class="nk-muted">{t("ai.table_ops.read_only")}</p>
    {:else}
      <div class="nk-row nk-ai-ops-controls">
        <div class="nk-ai-ops-field">
          <label class="nk-label" for="ai-ops-scope-select">
            {t("ai.table_ops.scope_label")}
          </label>
          <select
            id="ai-ops-scope-select"
            class="nk-input"
            bind:value={scope}
            data-testid="ai-ops-scope-select"
          >
            <option value="current_page">
              {t("ai.table_ops.scope_current_page", { count: currentPageRecordUids.length })}
            </option>
            <option value="selected">
              {t("ai.table_ops.scope_selected", { count: selectedRecordUids.length })}
            </option>
            <option value="all_filtered">{t("ai.table_ops.scope_all_filtered")}</option>
          </select>
        </div>

        <div class="nk-ai-ops-field">
          <label class="nk-label" for="ai-ops-field-select">
            {t("ai.table_ops.field_label")}
          </label>
          <select
            id="ai-ops-field-select"
            class="nk-input"
            bind:value={patchFieldUid}
            data-testid="ai-ops-field-select"
          >
            {#each editableFields as ef (ef.field_uid)}
              <option value={ef.field_uid}>{ef.name}</option>
            {/each}
          </select>
        </div>

        <div class="nk-ai-ops-field">
          <label class="nk-label" for="ai-ops-value-input">
            {t("ai.table_ops.value_label")}
          </label>
          <input
            id="ai-ops-value-input"
            class="nk-input"
            type="text"
            bind:value={patchRawValue}
            placeholder={t("ai.table_ops.value_placeholder")}
            data-testid="ai-ops-value-input"
          />
        </div>

        {#if selectedPatchField?.field_type === "currency"}
          <div class="nk-ai-ops-field nk-ai-ops-currency-field">
            <label class="nk-label" for="ai-ops-currency-input">
              {t("ai.table_ops.currency_label")}
            </label>
            <input
              id="ai-ops-currency-input"
              class="nk-input"
              type="text"
              bind:value={patchCurrencyCode}
              data-testid="ai-ops-currency-input"
            />
          </div>
        {/if}
      </div>

      <div class="nk-row nk-ai-ops-actions">
        <label class="nk-ai-ops-check">
          <input
            type="checkbox"
            bind:checked={protectManualValues}
            data-testid="ai-ops-protect-manual-checkbox"
          />
          <span>{t("ai.table_ops.protect_manual_label")}</span>
        </label>

        <button
          type="button"
          class="nk-button nk-button-primary"
          disabled={batchBusy || editableFields.length === 0}
          data-testid="ai-ops-preview-btn"
          onclick={() => void previewBatchUpdate()}
        >
          {batchBusy ? t("ai.table_ops.previewing") : t("ai.table_ops.preview_btn")}
        </button>
      </div>

      {#if batchError}
        <p class="nk-error" role="alert" data-testid="ai-ops-batch-error">{batchError}</p>
      {/if}

      {#if batchNotice}
        <p class="nk-ai-ops-notice" role="status" aria-live="polite" data-testid="ai-ops-batch-notice">
          {batchNotice}
        </p>
      {/if}

      {#if activeBatch}
        <div class="nk-ai-ops-batch-card" data-testid="ai-ops-batch-card">
          <div class="nk-row nk-ai-ops-badges">
            <span class="nk-badge" data-testid="ai-ops-batch-uid">
              {activeBatch.batch_uid}
            </span>
            <span
              class="nk-badge"
              class:nk-badge-ok={activeBatch.status === "succeeded"}
              class:nk-badge-warn={activeBatch.status === "partial_failed" || activeBatch.status === "failed"}
              data-testid="ai-ops-batch-status"
            >
              {t(batchStatusI18nKey(activeBatch.status))}
            </span>
            <span class="nk-badge" data-testid="ai-ops-frozen-count">
              {t("ai.table_ops.frozen_count", { count: activeBatch.total_rows })}
            </span>
            <span class="nk-badge nk-badge-ok" data-testid="ai-ops-count-succeeded">
              {t("ai.table_ops.count_succeeded", { count: activeBatch.succeeded_count })}
            </span>
            <span class="nk-badge nk-badge-warn" data-testid="ai-ops-count-failed">
              {t("ai.table_ops.count_failed", { count: activeBatch.failed_count })}
            </span>
            <span class="nk-badge nk-badge-manual" data-testid="ai-ops-count-manual">
              {t("ai.table_ops.count_manual", { count: activeBatch.manual_protected_count })}
            </span>
          </div>

          <p class="nk-muted nk-ai-ops-note">{t("ai.table_ops.frozen_guarantee")}</p>

          <div class="nk-row nk-ai-ops-actions">
            {#if activeBatch.status === "preview"}
              <button
                type="button"
                class="nk-button nk-button-primary"
                disabled={batchBusy || activeBatch.total_rows === 0}
                data-testid="ai-ops-commit-btn"
                onclick={() => void commitBatchUpdate()}
              >
                {batchBusy ? t("ai.table_ops.committing") : t("ai.table_ops.commit_btn")}
              </button>
              <button
                type="button"
                class="nk-button"
                disabled={batchBusy}
                data-testid="ai-ops-reset-btn"
                onclick={resetBatchPreview}
              >
                {t("ai.table_ops.cancel_preview_btn")}
              </button>
            {/if}

            {#if activeBatch.failed_count > 0}
              <label class="nk-ai-ops-check">
                <input
                  type="checkbox"
                  bind:checked={refreshVersionsOnRetry}
                  data-testid="ai-ops-refresh-versions-checkbox"
                />
                <span>{t("ai.table_ops.refresh_versions_label")}</span>
              </label>

              <button
                type="button"
                class="nk-button nk-button-primary"
                disabled={batchBusy}
                data-testid="ai-ops-retry-failed-btn"
                onclick={() => void retryFailedRows()}
              >
                {batchBusy ? t("ai.table_ops.retrying") : t("ai.table_ops.retry_failed_btn")}
              </button>

              <button
                type="button"
                class="nk-button"
                disabled={csvDownloadBusy}
                data-testid="ai-ops-download-csv-btn"
                onclick={() => void downloadErrorsCsv()}
              >
                {csvDownloadBusy ? t("ai.table_ops.downloading_csv") : t("ai.table_ops.download_csv_btn")}
              </button>

              {#if lastCsvDownloaded}
                <span class="nk-muted" data-testid="ai-ops-csv-downloaded">
                  {t("ai.table_ops.csv_downloaded")}
                </span>
              {/if}
            {/if}
          </div>

          {#if activeBatch.rows.length > 0}
            <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
            <div
              class="nk-ai-ops-table-wrap"
              role="region"
              aria-label={t("ai.table_ops.batch_rows_region")}
              tabindex="0"
            >
              <table class="nk-ai-ops-table" data-testid="ai-ops-rows-table">
                <thead>
                  <tr>
                    <th>{t("ai.table_ops.col_record_uid")}</th>
                    <th>{t("ai.table_ops.col_version")}</th>
                    <th>{t("ai.table_ops.col_status")}</th>
                    <th>{t("ai.table_ops.col_attempts")}</th>
                    <th>{t("ai.table_ops.col_detail")}</th>
                  </tr>
                </thead>
                <tbody>
                  {#each activeBatch.rows as row (row.row_uid)}
                    <tr data-testid={`ai-ops-row-${row.record_uid}`}>
                      <td><code>{row.record_uid}</code></td>
                      <td>
                        v{row.expected_version}
                        {#if row.applied_version != null}
                          → v{row.applied_version}
                        {/if}
                      </td>
                      <td>
                        <span
                          class="nk-badge"
                          class:nk-badge-ok={row.status === "succeeded"}
                          class:nk-badge-warn={row.status === "failed"}
                          class:nk-badge-manual={row.status === "manual_protected"}
                          data-testid={`ai-ops-row-status-${row.record_uid}`}
                        >
                          {t(rowStatusI18nKey(row.status))}
                        </span>
                        {#if row.protected_field_uids.length > 0}
                          <span
                            class="nk-badge nk-badge-manual"
                            data-testid={`ai-ops-manual-badge-${row.record_uid}`}
                          >
                            {t("ai.table_ops.manual_protected_badge", {
                              fields: row.protected_field_uids.map(fieldNameByUid).join(", "),
                            })}
                          </span>
                        {/if}
                      </td>
                      <td>{row.attempt_count}</td>
                      <td>
                        {#if row.error_code || row.error_message}
                          <div class="nk-ai-ops-row-err">
                            <strong>{row.error_code ?? ""}</strong>
                            {#if row.error_message}
                              <span> {row.error_message}</span>
                            {/if}
                          </div>
                        {/if}
                        {#if row.status === "failed" && selectedPatchField}
                          <input
                            type="text"
                            class="nk-input nk-ai-ops-override-input"
                            aria-label={t("ai.table_ops.override_label", { record: row.record_uid })}
                            placeholder={t("ai.table_ops.override_placeholder")}
                            value={rowOverrideValues[row.record_uid] ?? ""}
                            data-testid={`ai-ops-override-input-${row.record_uid}`}
                            oninput={(e) => setRowOverride(row.record_uid, e.currentTarget.value)}
                          />
                        {/if}
                      </td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            </div>
          {/if}
        </div>
      {/if}
    {/if}
  </div>
</section>

<style>
  .nk-ai-ops-panel {
    margin-bottom: 1rem;
    border: 1px solid var(--nk-border, #d0d7de);
    display: flex;
    flex-direction: column;
    gap: 1rem;
  }
  .nk-ai-ops-header {
    justify-content: space-between;
    align-items: flex-start;
    gap: 0.75rem;
    flex-wrap: wrap;
  }
  .nk-ai-ops-heading {
    margin: 0;
    font-size: 1.05rem;
  }
  .nk-ai-ops-subheading {
    margin: 0 0 0.25rem 0;
    font-size: 0.95rem;
  }
  .nk-ai-ops-sub,
  .nk-ai-ops-note {
    margin: 0.2rem 0 0 0;
    font-size: 0.85rem;
  }
  .nk-ai-ops-section {
    border-top: 1px solid var(--nk-border, #e5e7eb);
    padding-top: 0.75rem;
    display: flex;
    flex-direction: column;
    gap: 0.6rem;
  }
  .nk-ai-ops-controls {
    gap: 0.75rem;
    flex-wrap: wrap;
    align-items: flex-end;
  }
  .nk-ai-ops-field {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    min-width: 11rem;
    flex: 1 1 11rem;
  }
  .nk-ai-ops-currency-field {
    max-width: 7rem;
    min-width: 6rem;
    flex: 0 1 7rem;
  }
  .nk-ai-ops-agg-picker {
    border: 1px solid var(--nk-border, #d0d7de);
    border-radius: 0.375rem;
    padding: 0.35rem 0.6rem;
    margin: 0;
  }
  .nk-ai-ops-chip-row,
  .nk-ai-ops-badges,
  .nk-ai-ops-actions {
    gap: 0.5rem;
    flex-wrap: wrap;
    align-items: center;
  }
  .nk-ai-ops-check {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    font-size: 0.85rem;
    cursor: pointer;
  }
  .nk-ai-ops-result,
  .nk-ai-ops-batch-card {
    background: var(--nk-surface-subtle, #f8fafc);
    border: 1px solid var(--nk-border, #e2e8f0);
    border-radius: 0.5rem;
    padding: 0.75rem;
    display: flex;
    flex-direction: column;
    gap: 0.6rem;
  }
  .nk-ai-ops-agg-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(14rem, 1fr));
    gap: 0.6rem;
  }
  .nk-ai-ops-agg-card {
    background: var(--nk-surface, #ffffff);
    border: 1px solid var(--nk-border, #e2e8f0);
    border-radius: 0.4rem;
    padding: 0.6rem;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }
  .nk-ai-ops-agg-title {
    font-weight: 600;
    font-size: 0.9rem;
  }
  .nk-ai-ops-mixed-note {
    margin: 0;
    font-size: 0.8rem;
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
  .nk-badge-warn {
    background: #fef3c7;
    color: #92400e;
  }
  .nk-badge-manual {
    background: #dbeafe;
    color: #1e40af;
  }
  .nk-badge-currency {
    background: #f1f5f9;
    color: #0f172a;
    border: 1px solid #cbd5e1;
  }
  .nk-ai-ops-notice {
    margin: 0;
    padding: 0.45rem 0.65rem;
    border-radius: 0.375rem;
    background: #ecfdf5;
    color: #065f46;
    font-size: 0.85rem;
  }
  .nk-ai-ops-table-wrap {
    overflow-x: auto;
    max-width: 100%;
    border: 1px solid var(--nk-border, #e2e8f0);
    border-radius: 0.375rem;
    background: var(--nk-surface, #ffffff);
  }
  .nk-ai-ops-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.84rem;
  }
  .nk-ai-ops-table th,
  .nk-ai-ops-table td {
    text-align: left;
    padding: 0.45rem 0.6rem;
    border-bottom: 1px solid var(--nk-border, #e2e8f0);
    vertical-align: top;
  }
  .nk-ai-ops-row-err {
    color: #b91c1c;
    font-size: 0.8rem;
    margin-bottom: 0.25rem;
  }
  .nk-ai-ops-override-input {
    margin-top: 0.25rem;
    min-width: 8rem;
    font-size: 0.82rem;
  }
</style>

<script lang="ts">
  import { apiRequest, type ApiError } from "../api/client";
  import type { MessageParams } from "../i18n/index";
  import type { FieldDef } from "../tables/types";
  import {
    AUTOFILL_OUTPUT_TYPES,
    autofillCandidateFields,
    availableInputFields,
    buildConfigureAutofillPayload,
    buildRunAutofillPayload,
    cellStatusI18nKey,
    formatRunTimestamp,
    formatSourceSummary,
    isQuotaExceededError,
    type AutofillCellStateView,
    type AutofillConfigView,
    type AutofillOverwriteScope,
    type AutofillRunResult,
    type AutofillStatesResponse,
    type AutofillTriggerMode,
  } from "./autofillHelpers";

  type Translator = (id: string, params?: MessageParams) => string;

  let {
    t,
    projectUid,
    tableUid,
    tableName,
    fields,
    canWrite = true,
    onClose,
    onMutated,
  }: {
    t: Translator;
    projectUid: string;
    tableUid: string;
    tableName: string;
    fields: FieldDef[];
    canWrite?: boolean;
    onClose?: () => void;
    onMutated?: () => void;
  } = $props();

  const candidateFields = $derived(autofillCandidateFields(fields));
  const fieldNameMap = $derived(
    Object.fromEntries(fields.map((f) => [f.field_uid, f.name])) as Record<string, string>,
  );

  let targetFieldUid = $state("");
  let lastLoadedKey = $state("");

  const inputChoices = $derived(availableInputFields(fields, targetFieldUid));

  let inputFieldUids = $state<string[]>([]);
  let modelId = $state("nookrel-deterministic-v1");
  let promptTemplate = $state("");
  let outputType = $state("text");
  let triggerMode = $state<AutofillTriggerMode>("manual");
  let overwriteScope = $state<AutofillOverwriteScope>("empty_only");
  let protectManualValues = $state(true);
  let dailyCallLimit = $state<string | number | null>(100);
  let monthlyCallLimit = $state<string | number | null>(3000);
  let enabled = $state(true);
  let confirmAllOverwrite = $state(false);

  let config = $state<AutofillConfigView | null>(null);
  let cellStates = $state<AutofillCellStateView[]>([]);
  let lastRun = $state<AutofillRunResult | null>(null);
  let loading = $state(false);
  let saving = $state(false);
  let running = $state(false);
  let regenBusyRecordUid = $state<string | null>(null);
  let errorMsg = $state<string | null>(null);
  let noticeMsg = $state<string | null>(null);

  function applyConfigToForm(cfg: AutofillConfigView | null, fallbackFieldUid: string): void {
    if (cfg) {
      inputFieldUids = [...cfg.input_field_uids];
      modelId = cfg.model_id ?? cfg.model_uid ?? "";
      promptTemplate = cfg.prompt_template;
      outputType = cfg.output_type;
      triggerMode = (cfg.trigger_mode as AutofillTriggerMode) || "manual";
      overwriteScope = (cfg.overwrite_scope as AutofillOverwriteScope) || "empty_only";
      protectManualValues = cfg.protect_manual_values;
      dailyCallLimit = cfg.daily_call_limit;
      monthlyCallLimit = cfg.monthly_call_limit;
      enabled = cfg.enabled;
    } else {
      const defaultInputs = availableInputFields(fields, fallbackFieldUid)
        .filter((f) => f.is_primary)
        .map((f) => f.field_uid);
      inputFieldUids = defaultInputs;
      modelId = "nookrel-deterministic-v1";
      promptTemplate = "";
      outputType = "text";
      triggerMode = "manual";
      overwriteScope = "empty_only";
      protectManualValues = true;
      dailyCallLimit = 100;
      monthlyCallLimit = 3000;
      enabled = true;
    }
  }

  async function loadFieldAutofill(fUid: string, preserveError = false): Promise<void> {
    if (!fUid) return;
    loading = true;
    if (!preserveError) {
      errorMsg = null;
    }
    try {
      const res = await apiRequest<AutofillStatesResponse>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/fields/${encodeURIComponent(fUid)}/autofill/states`,
      );
      config = res.config;
      cellStates = Array.isArray(res.states) ? res.states : Array.isArray(res.items) ? res.items : [];
      applyConfigToForm(res.config, fUid);
    } catch (err) {
      const apiErr = err as ApiError;
      errorMsg = apiErr.message || t("system.error.internal");
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    const tUid = tableUid;
    const candidates = candidateFields;
    if (!targetFieldUid || !candidates.some((f) => f.field_uid === targetFieldUid)) {
      targetFieldUid = candidates[0]?.field_uid ?? "";
    }
    const key = `${tUid}:${targetFieldUid}`;
    if (targetFieldUid && key !== lastLoadedKey) {
      lastLoadedKey = key;
      lastRun = null;
      noticeMsg = null;
      void loadFieldAutofill(targetFieldUid);
    }
  });

  function toggleInputField(uid: string): void {
    if (inputFieldUids.includes(uid)) {
      inputFieldUids = inputFieldUids.filter((id) => id !== uid);
    } else {
      inputFieldUids = [...inputFieldUids, uid];
    }
  }

  function formatAutofillError(err: ApiError): string {
    if (isQuotaExceededError(err)) {
      return t("ai.autofill.error.quota_exceeded");
    }
    if (err.code === "SELF_LOOP_FORBIDDEN") {
      return t("ai.autofill.error.self_loop");
    }
    return err.message || t("system.error.internal");
  }

  async function saveConfig(): Promise<void> {
    if (!targetFieldUid) return;
    if (inputFieldUids.length === 0) {
      errorMsg = t("ai.autofill.error.no_inputs");
      return;
    }
    if (promptTemplate.trim().length === 0) {
      errorMsg = t("ai.autofill.error.no_prompt");
      return;
    }
    saving = true;
    errorMsg = null;
    noticeMsg = null;
    try {
      const payload = buildConfigureAutofillPayload({
        inputFieldUids,
        modelId,
        promptTemplate,
        outputType,
        triggerMode,
        overwriteScope,
        protectManualValues,
        dailyCallLimit,
        monthlyCallLimit,
        enabled,
      });
      const res = await apiRequest<{ config: AutofillConfigView }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/fields/${encodeURIComponent(targetFieldUid)}/autofill`,
        {
          method: "PUT",
          csrf: true,
          body: payload,
        },
      );
      config = res.config;
      applyConfigToForm(res.config, targetFieldUid);
      noticeMsg = t("ai.autofill.config_saved");
    } catch (err) {
      errorMsg = formatAutofillError(err as ApiError);
    } finally {
      saving = false;
    }
  }

  async function runAutofill(recordUid?: string): Promise<void> {
    if (!targetFieldUid) return;
    if (recordUid) {
      regenBusyRecordUid = recordUid;
    } else {
      running = true;
    }
    errorMsg = null;
    noticeMsg = null;
    try {
      const payload = buildRunAutofillPayload({
        ...(recordUid ? { recordUids: [recordUid] } : {}),
        mode: recordUid ? "regenerate" : "manual",
        confirmed: overwriteScope === "all_with_confirm" ? confirmAllOverwrite : true,
      });
      const res = await apiRequest<{ run: AutofillRunResult }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/fields/${encodeURIComponent(targetFieldUid)}/autofill/run`,
        {
          method: "POST",
          csrf: true,
          body: payload,
        },
      );
      lastRun = res.run;
      noticeMsg = t("ai.autofill.run_done", {
        calls: res.run.model_calls_made,
        succeeded: res.run.succeeded_count,
        failed: res.run.failed_count,
        skipped:
          res.run.skipped_manual_count +
          res.run.skipped_non_empty_count +
          res.run.skipped_dedup_count,
      });
      await loadFieldAutofill(targetFieldUid);
      onMutated?.();
    } catch (err) {
      errorMsg = formatAutofillError(err as ApiError);
      await loadFieldAutofill(targetFieldUid, true);
    } finally {
      running = false;
      regenBusyRecordUid = null;
    }
  }

  function handleFieldSelectChange(nextUid: string): void {
    targetFieldUid = nextUid;
    lastLoadedKey = `${tableUid}:${nextUid}`;
    lastRun = null;
    noticeMsg = null;
    void loadFieldAutofill(nextUid);
  }
</script>

<section
  class="nk-card nk-af-panel"
  data-testid="ai-autofill-panel"
  aria-label={t("ai.autofill.title")}
>
  <div class="nk-row nk-af-header">
    <div>
      <h3 class="nk-af-heading">{t("ai.autofill.title")}</h3>
      <p class="nk-muted nk-af-sub">
        {t("ai.autofill.subtitle", { table: tableName })}
      </p>
    </div>
    {#if onClose}
      <button
        type="button"
        class="nk-button"
        data-testid="ai-autofill-close-btn"
        onclick={onClose}
      >
        {t("ai.autofill.close")}
      </button>
    {/if}
  </div>

  {#if candidateFields.length === 0}
    <p class="nk-muted">{t("ai.autofill.no_fields")}</p>
  {:else}
    <div class="nk-row nk-af-controls">
      <div class="nk-af-field">
        <label class="nk-label" for="ai-autofill-field-select">
          {t("ai.autofill.target_field_label")}
        </label>
        <select
          id="ai-autofill-field-select"
          class="nk-input"
          value={targetFieldUid}
          data-testid="ai-autofill-field-select"
          onchange={(e) => handleFieldSelectChange(e.currentTarget.value)}
        >
          {#each candidateFields as cf (cf.field_uid)}
            <option value={cf.field_uid}>
              {cf.name} ({cf.field_type})
            </option>
          {/each}
        </select>
      </div>

      {#if config}
        <span class="nk-badge" data-testid="ai-autofill-quota-badge">
          {t("ai.autofill.quota_usage", {
            todayUsed: config.calls_used_today,
            todayLimit: config.daily_call_limit,
            monthUsed: config.calls_used_month,
            monthLimit: config.monthly_call_limit,
          })}
        </span>
      {/if}
    </div>

    {#if errorMsg}
      <p class="nk-error" role="alert" data-testid="ai-autofill-error">{errorMsg}</p>
    {/if}

    {#if noticeMsg}
      <p class="nk-af-notice" role="status" aria-live="polite" data-testid="ai-autofill-notice">
        {noticeMsg}
      </p>
    {/if}

    <!-- Section 1: Column Configuration -->
    <div class="nk-af-section" data-testid="ai-autofill-config-section">
      <h4 class="nk-af-subheading">{t("ai.autofill.config_heading")}</h4>
      <p class="nk-muted nk-af-note">{t("ai.autofill.loop_safe_note")}</p>

      <fieldset class="nk-af-fieldset" data-testid="ai-autofill-inputs">
        <legend class="nk-label">{t("ai.autofill.inputs_label")}</legend>
        <div class="nk-row nk-af-chips">
          {#each inputChoices as ic (ic.field_uid)}
            <label class="nk-af-check">
              <input
                type="checkbox"
                disabled={!canWrite}
                checked={inputFieldUids.includes(ic.field_uid)}
                data-testid={`ai-autofill-input-${ic.field_uid}`}
                onchange={() => toggleInputField(ic.field_uid)}
              />
              <span>{ic.name}</span>
            </label>
          {/each}
        </div>
      </fieldset>

      <div class="nk-row nk-af-controls">
        <div class="nk-af-field">
          <label class="nk-label" for="ai-autofill-model-input">
            {t("ai.autofill.model_label")}
          </label>
          <input
            id="ai-autofill-model-input"
            class="nk-input"
            type="text"
            disabled={!canWrite}
            bind:value={modelId}
            placeholder={t("ai.autofill.model_placeholder")}
            data-testid="ai-autofill-model-input"
          />
        </div>

        <div class="nk-af-field">
          <label class="nk-label" for="ai-autofill-output-type-select">
            {t("ai.autofill.output_type_label")}
          </label>
          <select
            id="ai-autofill-output-type-select"
            class="nk-input"
            disabled={!canWrite}
            bind:value={outputType}
            data-testid="ai-autofill-output-type-select"
          >
            {#each AUTOFILL_OUTPUT_TYPES as ot (ot)}
              <option value={ot}>{ot}</option>
            {/each}
          </select>
        </div>

        <div class="nk-af-field">
          <label class="nk-label" for="ai-autofill-trigger-select">
            {t("ai.autofill.trigger_label")}
          </label>
          <select
            id="ai-autofill-trigger-select"
            class="nk-input"
            disabled={!canWrite}
            bind:value={triggerMode}
            data-testid="ai-autofill-trigger-select"
          >
            <option value="manual">{t("ai.autofill.trigger.manual")}</option>
            <option value="on_create">{t("ai.autofill.trigger.on_create")}</option>
            <option value="on_input_change">{t("ai.autofill.trigger.on_input_change")}</option>
            <option value="scheduled">{t("ai.autofill.trigger.scheduled")}</option>
          </select>
        </div>

        <div class="nk-af-field">
          <label class="nk-label" for="ai-autofill-overwrite-select">
            {t("ai.autofill.overwrite_label")}
          </label>
          <select
            id="ai-autofill-overwrite-select"
            class="nk-input"
            disabled={!canWrite}
            bind:value={overwriteScope}
            data-testid="ai-autofill-overwrite-select"
          >
            <option value="empty_only">{t("ai.autofill.overwrite.empty_only")}</option>
            <option value="ai_only">{t("ai.autofill.overwrite.ai_only")}</option>
            <option value="all_with_confirm">{t("ai.autofill.overwrite.all_with_confirm")}</option>
          </select>
        </div>

        <div class="nk-af-field nk-af-num-field">
          <label class="nk-label" for="ai-autofill-daily-limit-input">
            {t("ai.autofill.daily_limit_label")}
          </label>
          <input
            id="ai-autofill-daily-limit-input"
            class="nk-input"
            type="number"
            min="0"
            disabled={!canWrite}
            bind:value={dailyCallLimit}
            data-testid="ai-autofill-daily-limit-input"
          />
        </div>

        <div class="nk-af-field nk-af-num-field">
          <label class="nk-label" for="ai-autofill-monthly-limit-input">
            {t("ai.autofill.monthly_limit_label")}
          </label>
          <input
            id="ai-autofill-monthly-limit-input"
            class="nk-input"
            type="number"
            min="0"
            disabled={!canWrite}
            bind:value={monthlyCallLimit}
            data-testid="ai-autofill-monthly-limit-input"
          />
        </div>
      </div>

      <div class="nk-af-field">
        <label class="nk-label" for="ai-autofill-prompt-input">
          {t("ai.autofill.prompt_label")}
        </label>
        <textarea
          id="ai-autofill-prompt-input"
          class="nk-input nk-af-textarea"
          rows="2"
          disabled={!canWrite}
          bind:value={promptTemplate}
          placeholder={t("ai.autofill.prompt_placeholder")}
          data-testid="ai-autofill-prompt-input"
        ></textarea>
      </div>

      <div class="nk-row nk-af-actions">
        <label class="nk-af-check">
          <input
            type="checkbox"
            disabled={!canWrite}
            bind:checked={protectManualValues}
            data-testid="ai-autofill-protect-manual-checkbox"
          />
          <span>{t("ai.autofill.protect_manual_label")}</span>
        </label>

        {#if canWrite}
          <button
            type="button"
            class="nk-button nk-button-primary"
            disabled={saving || loading}
            data-testid="ai-autofill-save-btn"
            onclick={() => void saveConfig()}
          >
            {saving ? t("ai.autofill.saving") : t("ai.autofill.save_btn")}
          </button>
        {/if}
      </div>
    </div>

    <!-- Section 2: Manual Run & Deduplication Summary -->
    <div class="nk-af-section" data-testid="ai-autofill-run-section">
      <h4 class="nk-af-subheading">{t("ai.autofill.run_heading")}</h4>
      <div class="nk-row nk-af-actions">
        {#if overwriteScope === "all_with_confirm"}
          <label class="nk-af-check">
            <input
              type="checkbox"
              bind:checked={confirmAllOverwrite}
              data-testid="ai-autofill-confirm-overwrite-checkbox"
            />
            <span>{t("ai.autofill.confirm_overwrite_label")}</span>
          </label>
        {/if}

        {#if canWrite}
          <button
            type="button"
            class="nk-button nk-button-primary"
            disabled={running || loading || !config}
            data-testid="ai-autofill-run-btn"
            onclick={() => void runAutofill()}
          >
            {running ? t("ai.autofill.running") : t("ai.autofill.run_btn")}
          </button>
        {/if}

        <button
          type="button"
          class="nk-button"
          disabled={loading}
          data-testid="ai-autofill-refresh-btn"
          onclick={() => void loadFieldAutofill(targetFieldUid)}
        >
          {t("ai.autofill.refresh_btn")}
        </button>
      </div>

      {#if lastRun}
        <div class="nk-row nk-af-badges" data-testid="ai-autofill-run-summary">
          <span class="nk-badge" data-testid="ai-autofill-calls-count">
            {t("ai.autofill.summary_calls", { count: lastRun.model_calls_made })}
          </span>
          <span class="nk-badge nk-badge-ok" data-testid="ai-autofill-succeeded-count">
            {t("ai.autofill.summary_succeeded", { count: lastRun.succeeded_count })}
          </span>
          <span class="nk-badge nk-badge-warn" data-testid="ai-autofill-failed-count">
            {t("ai.autofill.summary_failed", { count: lastRun.failed_count })}
          </span>
          <span class="nk-badge nk-badge-manual" data-testid="ai-autofill-manual-count">
            {t("ai.autofill.summary_manual", { count: lastRun.skipped_manual_count })}
          </span>
          <span class="nk-badge" data-testid="ai-autofill-dedup-count">
            {t("ai.autofill.summary_dedup", {
              count: lastRun.skipped_dedup_count + lastRun.skipped_non_empty_count,
            })}
          </span>
        </div>
      {/if}
    </div>

    <!-- Section 3: Per-Cell Metadata & Regenerate Table -->
    <div class="nk-af-section" data-testid="ai-autofill-states-section">
      <h4 class="nk-af-subheading">{t("ai.autofill.states_heading")}</h4>
      {#if cellStates.length === 0}
        <p class="nk-muted" data-testid="ai-autofill-states-empty">
          {t("ai.autofill.states_empty")}
        </p>
      {:else}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div
          class="nk-af-table-wrap"
          role="region"
          aria-label={t("ai.autofill.states_region")}
          tabindex="0"
        >
          <table class="nk-af-table" data-testid="ai-autofill-states-table">
            <thead>
              <tr>
                <th>{t("ai.autofill.col_record")}</th>
                <th>{t("ai.autofill.col_status")}</th>
                <th>{t("ai.autofill.col_source")}</th>
                <th>{t("ai.autofill.col_model")}</th>
                <th>{t("ai.autofill.col_ran_at")}</th>
                <th>{t("ai.autofill.col_failure")}</th>
                {#if canWrite}
                  <th>{t("ai.autofill.col_action")}</th>
                {/if}
              </tr>
            </thead>
            <tbody>
              {#each cellStates as st (st.record_uid)}
                <tr data-testid={`ai-autofill-cell-row-${st.record_uid}`}>
                  <td><code>{st.record_uid}</code></td>
                  <td>
                    <span
                      class="nk-badge"
                      class:nk-badge-ok={st.status === "succeeded"}
                      class:nk-badge-warn={st.status === "failed" || st.status === "blocked_quota"}
                      class:nk-badge-manual={st.status === "skipped_manual"}
                      data-testid={`ai-autofill-cell-status-${st.record_uid}`}
                    >
                      {t(cellStatusI18nKey(st.status))}
                    </span>
                  </td>
                  <td data-testid={`ai-autofill-cell-source-${st.record_uid}`}>
                    <div>{formatSourceSummary(st.source_summary, fieldNameMap)}</div>
                    {#if st.trigger_source}
                      <span class="nk-muted nk-af-tiny">{st.trigger_source}</span>
                    {/if}
                  </td>
                  <td data-testid={`ai-autofill-cell-model-${st.record_uid}`}>
                    {st.model_id || st.model_uid || "—"}
                  </td>
                  <td data-testid={`ai-autofill-cell-time-${st.record_uid}`}>
                    {formatRunTimestamp(st.ran_at_ms)}
                  </td>
                  <td data-testid={`ai-autofill-cell-failure-${st.record_uid}`}>
                    {#if st.failure_reason}
                      <span class="nk-af-fail-text">{st.failure_reason}</span>
                    {:else}
                      <span class="nk-muted">—</span>
                    {/if}
                  </td>
                  {#if canWrite}
                    <td>
                      <button
                        type="button"
                        class="nk-button nk-af-regen-btn"
                        disabled={running || regenBusyRecordUid === st.record_uid}
                        data-testid={`ai-autofill-regen-btn-${st.record_uid}`}
                        onclick={() => void runAutofill(st.record_uid)}
                      >
                        {regenBusyRecordUid === st.record_uid
                          ? t("ai.autofill.regenerating")
                          : t("ai.autofill.regenerate_btn")}
                      </button>
                    </td>
                  {/if}
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </div>
  {/if}
</section>

<style>
  .nk-af-panel {
    margin-bottom: 1rem;
    border: 1px solid var(--nk-border, #d0d7de);
    display: flex;
    flex-direction: column;
    gap: 0.9rem;
  }
  .nk-af-header {
    justify-content: space-between;
    align-items: flex-start;
    gap: 0.75rem;
    flex-wrap: wrap;
  }
  .nk-af-heading {
    margin: 0;
    font-size: 1.05rem;
  }
  .nk-af-subheading {
    margin: 0 0 0.25rem 0;
    font-size: 0.95rem;
  }
  .nk-af-sub,
  .nk-af-note {
    margin: 0.2rem 0 0 0;
    font-size: 0.85rem;
  }
  .nk-af-section {
    border-top: 1px solid var(--nk-border, #e5e7eb);
    padding-top: 0.75rem;
    display: flex;
    flex-direction: column;
    gap: 0.6rem;
  }
  .nk-af-controls {
    gap: 0.7rem;
    flex-wrap: wrap;
    align-items: flex-end;
  }
  .nk-af-field {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    min-width: 10.5rem;
    flex: 1 1 10.5rem;
  }
  .nk-af-num-field {
    min-width: 7.5rem;
    max-width: 9rem;
    flex: 0 1 8.5rem;
  }
  .nk-af-textarea {
    width: 100%;
    box-sizing: border-box;
    resize: vertical;
  }
  .nk-af-fieldset {
    border: 1px solid var(--nk-border, #d0d7de);
    border-radius: 0.375rem;
    padding: 0.45rem 0.65rem;
    margin: 0;
  }
  .nk-af-chips,
  .nk-af-actions,
  .nk-af-badges {
    gap: 0.5rem;
    flex-wrap: wrap;
    align-items: center;
  }
  .nk-af-check {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    font-size: 0.85rem;
    cursor: pointer;
  }
  .nk-af-notice {
    margin: 0;
    padding: 0.45rem 0.65rem;
    border-radius: 0.375rem;
    background: #ecfdf5;
    color: #065f46;
    font-size: 0.85rem;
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
  .nk-af-table-wrap {
    overflow-x: auto;
    max-width: 100%;
    border: 1px solid var(--nk-border, #e2e8f0);
    border-radius: 0.375rem;
    background: var(--nk-surface, #ffffff);
  }
  .nk-af-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.83rem;
  }
  .nk-af-table th,
  .nk-af-table td {
    text-align: left;
    padding: 0.45rem 0.6rem;
    border-bottom: 1px solid var(--nk-border, #e2e8f0);
    vertical-align: top;
  }
  .nk-af-tiny {
    display: block;
    font-size: 0.74rem;
  }
  .nk-af-fail-text {
    color: #b91c1c;
    font-size: 0.8rem;
  }
  .nk-af-regen-btn {
    padding: 0.2rem 0.55rem;
    font-size: 0.8rem;
  }
</style>

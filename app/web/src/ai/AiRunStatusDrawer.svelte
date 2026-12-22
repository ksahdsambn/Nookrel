<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest } from "../api/client";
  import Icon from "../ui/Icon.svelte";
  import { liquidGlass } from "../ui/liquidGlass";
  import {
    canCancelRun,
    canRestoreRun,
    canRetryRun,
    extractRestoreConflicts,
    formatRunError,
    runStatusLabel,
    runStepStatusLabel,
    type AiRunDetail,
    type AiRunRestoreConflict,
  } from "./executionHelpers";
  import type { Locale } from "../i18n/index";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  let {
    t,
    locale = "zh-CN",
    projectUid,
    initialRunUid = null,
    initialRun = null,
    onClose,
    onRunUpdated,
  }: {
    t: Translator;
    locale?: Locale;
    projectUid: string | null;
    initialRunUid?: string | null | undefined;
    initialRun?: AiRunDetail | null | undefined;
    onClose?: (() => void) | undefined;
    onRunUpdated?: ((run: AiRunDetail) => void) | undefined;
  } = $props();

  let runUidInput = $state("");
  let run = $state<AiRunDetail | null>(null);
  let loading = $state(false);
  let acting = $state<"cancel" | "retry" | "restore" | null>(null);
  let errMsg = $state<string | null>(null);
  let statusNotice = $state<string | null>(null);
  let lastLoadedUid = $state<string | null>(null);

  const effectiveProjectUid = $derived(run?.project_uid || projectUid || "");
  const steps = $derived(Array.isArray(run?.steps) ? run!.steps : []);
  const restoreConflicts = $derived(extractRestoreConflicts(run));

  function formatTimestamp(ms: number | null | undefined): string {
    if (!ms || !Number.isFinite(ms)) return t("ai.plan.none");
    try {
      return new Intl.DateTimeFormat(locale, {
        dateStyle: "medium",
        timeStyle: "short",
      }).format(new Date(ms));
    } catch {
      return new Date(ms).toISOString();
    }
  }

  function formatStructured(val: unknown): string {
    if (val === null || val === undefined || val === "") return t("ai.plan.none");
    if (typeof val === "string" || typeof val === "number" || typeof val === "boolean") {
      return String(val);
    }
    if (Array.isArray(val)) {
      return val.length === 0 ? t("ai.plan.none") : JSON.stringify(val);
    }
    try {
      return JSON.stringify(val);
    } catch {
      return String(val);
    }
  }

  function formatConflictItem(c: AiRunRestoreConflict): string {
    return t("ai.run.restore_conflict_item", {
      kind: c.resource_kind,
      uid: c.resource_uid || t("ai.plan.none"),
      expected: String(c.expected_version ?? t("ai.plan.none")),
      current: String(c.current_version ?? t("ai.plan.none")),
    });
  }

  async function loadRun(targetUid: string, preserveNotice = false): Promise<void> {
    const puid = projectUid || run?.project_uid || "";
    const trimmed = targetUid.trim();
    if (!trimmed || !puid) return;
    loading = true;
    errMsg = null;
    if (!preserveNotice) {
      statusNotice = null;
    }
    try {
      const res = await apiRequest<{ run: AiRunDetail }>(
        `/api/v1/projects/${encodeURIComponent(puid)}/ai/runs/${encodeURIComponent(trimmed)}`,
      );
      run = res.run;
      runUidInput = res.run.run_uid;
      lastLoadedUid = res.run.run_uid;
      onRunUpdated?.(res.run);
    } catch (e) {
      errMsg = formatRunError(t, e);
    } finally {
      loading = false;
    }
  }

  function handleLoadSubmit(ev: SubmitEvent): void {
    ev.preventDefault();
    if (!runUidInput.trim()) return;
    void loadRun(runUidInput.trim());
  }

  async function handleCancel(): Promise<void> {
    if (!run || !effectiveProjectUid || acting) return;
    acting = "cancel";
    errMsg = null;
    statusNotice = null;
    try {
      const res = await apiRequest<{ run: AiRunDetail }>(
        `/api/v1/projects/${encodeURIComponent(effectiveProjectUid)}/ai/runs/${encodeURIComponent(run.run_uid)}/cancel`,
        { method: "POST", csrf: true, body: {} },
      );
      run = res.run;
      statusNotice = t("ai.run.canceled_notice");
      onRunUpdated?.(res.run);
    } catch (e) {
      errMsg = formatRunError(t, e);
    } finally {
      acting = null;
    }
  }

  async function handleRetry(): Promise<void> {
    if (!run || !effectiveProjectUid || acting) return;
    acting = "retry";
    errMsg = null;
    statusNotice = null;
    try {
      const res = await apiRequest<{ run: AiRunDetail }>(
        `/api/v1/projects/${encodeURIComponent(effectiveProjectUid)}/ai/runs/${encodeURIComponent(run.run_uid)}/retry`,
        { method: "POST", csrf: true, body: {} },
      );
      run = res.run;
      statusNotice = t("ai.run.retried_notice");
      onRunUpdated?.(res.run);
    } catch (e) {
      errMsg = formatRunError(t, e);
    } finally {
      acting = null;
    }
  }

  async function handleRestore(): Promise<void> {
    if (!run || !effectiveProjectUid || acting) return;
    acting = "restore";
    errMsg = null;
    statusNotice = null;
    try {
      const res = await apiRequest<{ run: AiRunDetail }>(
        `/api/v1/projects/${encodeURIComponent(effectiveProjectUid)}/ai/runs/${encodeURIComponent(run.run_uid)}/restore`,
        { method: "POST", csrf: true, body: {} },
      );
      run = res.run;
      statusNotice = t("ai.run.restored_notice");
      onRunUpdated?.(res.run);
    } catch (e) {
      errMsg = formatRunError(t, e);
    } finally {
      acting = null;
    }
  }

  $effect(() => {
    if (initialRun && initialRun.run_uid !== run?.run_uid) {
      run = initialRun;
      runUidInput = initialRun.run_uid;
      lastLoadedUid = initialRun.run_uid;
    }
  });

  $effect(() => {
    const nextUid = initialRunUid?.trim() ?? null;
    if (nextUid && nextUid !== lastLoadedUid && projectUid) {
      lastLoadedUid = nextUid;
      runUidInput = nextUid;
      void loadRun(nextUid);
    }
  });

  onMount(() => {
    if (initialRun) {
      run = initialRun;
      runUidInput = initialRun.run_uid;
      lastLoadedUid = initialRun.run_uid;
      return;
    }
    const fromProp = initialRunUid?.trim() ?? "";
    const fromQuery =
      typeof window !== "undefined"
        ? (new URLSearchParams(window.location.search).get("run")?.trim() ?? "")
        : "";
    const target = fromProp || fromQuery;
    if (target && projectUid) {
      lastLoadedUid = target;
      runUidInput = target;
      void loadRun(target);
    }
  });
</script>

<section
  class="nk-run-drawer liquid-glass liquid-glass--modal nk-materialize"
  use:liquidGlass
  aria-label={t("ai.run.drawer_title")}
  data-testid="ai-run-status-drawer"
>
  <div class="nk-run-header">
    <div class="nk-run-brand">
      <span class="nk-run-medallion" aria-hidden="true">
        <Icon name="cpu" size={16} />
      </span>
      <h3 class="nk-run-title">{t("ai.run.drawer_title")}</h3>
    </div>
    <div class="nk-row">
      {#if run}
        <button
          type="button"
          class="nk-button nk-run-icon-pill"
          disabled={loading}
          aria-label={t("ai.run.refresh")}
          title={t("ai.run.refresh")}
          data-testid="run-refresh-btn"
          onclick={() => void loadRun(run!.run_uid, true)}
        >
          <Icon name="refresh" size={13} />
          <span>{t("ai.run.refresh")}</span>
        </button>
      {/if}
      {#if onClose}
        <button
          type="button"
          class="nk-run-close-btn"
          aria-label={t("ai.run.close")}
          title={t("ai.run.close")}
          data-testid="run-close-btn"
          onclick={onClose}
        >
          <Icon name="close" size={15} />
        </button>
      {/if}
    </div>
  </div>

  <form class="nk-run-loader" onsubmit={handleLoadSubmit}>
    <div class="nk-field nk-run-loader-field">
      <label for="nk-run-uid-input">{t("ai.run.uid_label")}</label>
      <input
        id="nk-run-uid-input"
        class="nk-input"
        type="text"
        placeholder={t("ai.run.uid_placeholder")}
        data-testid="run-uid-input"
        bind:value={runUidInput}
      />
    </div>
    <button
      type="submit"
      class="nk-button"
      disabled={loading || !runUidInput.trim() || !projectUid}
      data-testid="run-load-btn"
    >
      {t("ai.run.load_btn")}
    </button>
  </form>

  {#if errMsg}
    <p class="nk-alert-error" role="alert" data-testid="run-error-banner">{errMsg}</p>
  {/if}
  {#if statusNotice}
    <p class="nk-alert-success" role="status" data-testid="run-status-notice">{statusNotice}</p>
  {/if}

  {#if loading && !run}
    <p class="nk-muted">{t("system.status.loading")}</p>
  {:else if !run}
    <p class="nk-muted" data-testid="run-empty-state">{t("ai.run.empty_state")}</p>
  {:else}
    <section class="nk-run-box" data-testid="run-provenance">
      <div class="nk-run-header">
        <h4 class="nk-run-subtitle">{t("ai.run.provenance_title")}</h4>
        <span
          class={`nk-run-pill nk-run-status-${run.status}`}
          data-run-status={run.status}
          data-testid="run-status-pill"
        >
          {runStatusLabel(t, run.status)}
        </span>
      </div>

      <dl class="nk-run-metrics">
        <div class="nk-run-metric">
          <dt>{t("ai.run.summary_total")}</dt>
          <dd data-testid="run-metric-total">{run.total_steps}</dd>
        </div>
        <div class="nk-run-metric">
          <dt>{t("ai.run.summary_succeeded")}</dt>
          <dd data-testid="run-metric-succeeded">{run.succeeded_steps}</dd>
        </div>
        <div class="nk-run-metric">
          <dt>{t("ai.run.summary_failed")}</dt>
          <dd data-testid="run-metric-failed">{run.failed_steps}</dd>
        </div>
        <div class="nk-run-metric">
          <dt>{t("ai.run.summary_skipped")}</dt>
          <dd data-testid="run-metric-skipped">{run.skipped_steps}</dd>
        </div>
      </dl>

      <dl class="nk-run-dl">
        <div>
          <dt>{t("ai.run.meta_run_uid")}</dt>
          <dd class="nk-run-mono" data-testid="run-meta-uid">{run.run_uid}</dd>
        </div>
        <div>
          <dt>{t("ai.run.meta_batch_uid")}</dt>
          <dd class="nk-run-mono" data-testid="run-meta-batch">{run.batch_uid}</dd>
        </div>
        <div>
          <dt>{t("ai.run.meta_plan_uid")}</dt>
          <dd class="nk-run-mono" data-testid="run-meta-plan">{run.plan_uid}</dd>
        </div>
        <div>
          <dt>{t("ai.run.meta_channel")}</dt>
          <dd data-testid="run-meta-channel">{run.channel}</dd>
        </div>
        <div>
          <dt>{t("ai.run.meta_initiator")}</dt>
          <dd data-testid="run-meta-initiator">{run.initiator_uid} ({run.initiator_kind})</dd>
        </div>
        <div>
          <dt>{t("ai.run.meta_executor")}</dt>
          <dd data-testid="run-meta-executor">{run.executor_uid} ({run.executor_kind})</dd>
        </div>
        <div>
          <dt>{t("ai.run.meta_approver")}</dt>
          <dd data-testid="run-meta-approver">{run.approver_uid ?? t("ai.plan.none")}</dd>
        </div>
        <div>
          <dt>{t("ai.run.meta_model")}</dt>
          <dd data-testid="run-meta-model">
            {run.model_id || run.model_uid || t("ai.plan.none")}
          </dd>
        </div>
        <div>
          <dt>{t("ai.run.meta_tokens")}</dt>
          <dd data-testid="run-meta-tokens">
            {run.total_tokens} ({run.prompt_tokens} / {run.completion_tokens})
          </dd>
        </div>
        <div>
          <dt>{t("ai.run.meta_input_versions")}</dt>
          <dd class="nk-run-mono" data-testid="run-meta-inputs">
            {formatStructured(run.input_versions)}
          </dd>
        </div>
        <div>
          <dt>{t("ai.run.meta_started")}</dt>
          <dd>{formatTimestamp(run.started_at_ms)}</dd>
        </div>
        <div>
          <dt>{t("ai.run.meta_finished")}</dt>
          <dd>{formatTimestamp(run.finished_at_ms)}</dd>
        </div>
      </dl>

      <div class="nk-row nk-run-actions" data-testid="run-actions">
        {#if canCancelRun(run)}
          <button
            type="button"
            class="nk-button nk-button-danger"
            disabled={acting !== null}
            data-testid="run-cancel-btn"
            onclick={() => void handleCancel()}
          >
            {acting === "cancel" ? t("ai.run.canceling") : t("ai.run.cancel_btn")}
          </button>
        {/if}
        {#if canRetryRun(run)}
          <button
            type="button"
            class="nk-button nk-button-primary"
            disabled={acting !== null}
            data-testid="run-retry-btn"
            onclick={() => void handleRetry()}
          >
            {acting === "retry" ? t("ai.run.retrying") : t("ai.run.retry_btn")}
          </button>
        {/if}
        {#if canRestoreRun(run)}
          <button
            type="button"
            class="nk-button"
            disabled={acting !== null}
            data-testid="run-restore-btn"
            onclick={() => void handleRestore()}
          >
            {acting === "restore" ? t("ai.run.restoring") : t("ai.run.restore_btn")}
          </button>
        {/if}
      </div>
    </section>

    {#if restoreConflicts.length > 0}
      <section
        class="nk-run-conflicts"
        role="alert"
        aria-label={t("ai.run.restore_conflicts_title")}
        data-testid="run-restore-conflicts"
      >
        <h4 class="nk-run-subtitle">{t("ai.run.restore_conflicts_title")}</h4>
        <p class="nk-run-note">{t("ai.run.restore_conflicts_desc")}</p>
        <ul class="nk-run-conflict-list">
          {#each restoreConflicts as c, idx (`${idx}:${c.resource_uid}`)}
            <li>{formatConflictItem(c)}</li>
          {/each}
        </ul>
      </section>
    {/if}

    <section class="nk-run-section">
      <h4 class="nk-run-subtitle">{t("ai.run.steps_title")}</h4>
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div
        class="nk-run-table-wrap"
        role="region"
        aria-label={t("ai.run.steps_title")}
        tabindex="0"
      >
        <table class="nk-run-table" data-testid="run-steps-table">
          <thead>
            <tr>
              <th scope="col">{t("ai.run.col_step")}</th>
              <th scope="col">{t("ai.run.col_status")}</th>
              <th scope="col">{t("ai.run.col_attempts")}</th>
              <th scope="col">{t("ai.run.col_version")}</th>
              <th scope="col">{t("ai.run.col_readback")}</th>
            </tr>
          </thead>
          <tbody>
            {#each steps as step (step.step_uid)}
              <tr data-testid={`run-step-row-${step.step_uid}`}>
                <td>
                  <div><strong>#{step.seq_no} {step.resource_kind}</strong></div>
                  <div class="nk-run-mono">{step.resource_uid ?? t("ai.plan.none")}</div>
                  <div class="nk-muted">{step.action_kind}</div>
                </td>
                <td>
                  <span
                    class={`nk-run-pill nk-run-step-${step.status}`}
                    data-step-status={step.status}
                    data-testid={`run-step-status-${step.step_uid}`}
                  >
                    {runStepStatusLabel(t, step.status)}
                  </span>
                  {#if step.error_message || step.error_code}
                    <div class="nk-run-err-text">
                      {step.error_code ? `${step.error_code}: ` : ""}{step.error_message ?? ""}
                    </div>
                  {/if}
                </td>
                <td data-testid={`run-step-attempts-${step.step_uid}`}>{step.attempt_count}</td>
                <td class="nk-run-mono">
                  {step.expected_version ?? "-"} → {step.applied_version ?? "-"}
                </td>
                <td>
                  {#if step.readback_verified}
                    <span
                      class="nk-run-pill nk-run-step-succeeded"
                      data-readback="verified"
                      data-testid={`run-step-readback-${step.step_uid}`}
                    >
                      {t("ai.run.readback_ok")}
                    </span>
                  {:else if step.readback_error}
                    <span
                      class="nk-run-pill nk-run-step-failed"
                      data-readback="failed"
                      data-testid={`run-step-readback-${step.step_uid}`}
                    >
                      {t("ai.run.readback_failed")}
                    </span>
                    <div class="nk-run-err-text">{step.readback_error}</div>
                  {:else}
                    <span
                      class="nk-muted"
                      data-readback="pending"
                      data-testid={`run-step-readback-${step.step_uid}`}
                    >
                      {t("ai.run.readback_pending")}
                    </span>
                  {/if}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    </section>
  {/if}
</section>

<style>
  .nk-run-drawer {
    display: flex;
    flex-direction: column;
    gap: 0.72rem;
    border-radius: 1.15rem;
    padding: 0.92rem;
  }

  .nk-run-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    flex-wrap: wrap;
  }

  .nk-run-brand {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    min-width: 0;
  }

  .nk-run-medallion {
    width: 1.85rem;
    height: 1.85rem;
    border-radius: 0.6rem;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--nk-accent, #38bdf8);
    background: rgba(56, 189, 248, 0.16);
    flex-shrink: 0;
  }

  .nk-run-title {
    margin: 0;
    font-size: 0.98rem;
    font-weight: 700;
  }

  .nk-run-icon-pill {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    border-radius: 999px;
    padding: 0.28rem 0.62rem;
    font-size: 0.78rem;
  }

  .nk-run-close-btn {
    width: 1.85rem;
    height: 1.85rem;
    border-radius: 999px;
    border: none;
    background: rgba(148, 163, 184, 0.14);
    color: var(--nk-text);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    flex-shrink: 0;
  }

  .nk-run-close-btn:hover {
    background: rgba(148, 163, 184, 0.24);
  }

  .nk-run-subtitle {
    margin: 0 0 0.35rem 0;
    font-size: 0.8rem;
    font-weight: 650;
    letter-spacing: 0.03em;
    text-transform: uppercase;
    color: var(--nk-text-muted);
  }

  .nk-run-note {
    margin: 0;
    font-size: 0.82rem;
  }

  .nk-run-loader {
    display: flex;
    align-items: flex-end;
    gap: 0.5rem;
    flex-wrap: wrap;
  }

  .nk-run-loader-field {
    flex: 1 1 11rem;
    margin-bottom: 0;
  }

  /* Rule 3: subtle translucent grouping without nested heavy borders */
  .nk-run-box {
    background: rgba(148, 163, 184, 0.06);
    border: none;
    border-top: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.14));
    border-radius: 0.75rem;
    padding: 0.68rem;
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
    font-size: 0.83rem;
  }

  .nk-run-metrics {
    margin: 0;
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(5.2rem, 1fr));
    gap: 0.4rem;
  }

  .nk-run-metric {
    background: rgba(148, 163, 184, 0.09);
    border: none;
    border-radius: 0.65rem;
    padding: 0.4rem 0.52rem;
  }

  .nk-run-metric dt {
    font-size: 0.73rem;
    color: var(--nk-text-muted);
    font-weight: 600;
  }

  .nk-run-metric dd {
    margin: 0.1rem 0 0 0;
    font-size: 0.98rem;
    font-weight: 700;
    font-variant-numeric: tabular-nums;
    color: var(--nk-text);
  }

  .nk-run-dl {
    margin: 0;
    display: grid;
    gap: 0.28rem;
  }

  .nk-run-dl > div {
    display: flex;
    justify-content: space-between;
    gap: 0.5rem;
  }

  .nk-run-dl dt {
    font-weight: 600;
    color: var(--nk-text-muted);
  }

  .nk-run-dl dd {
    margin: 0;
    text-align: right;
    word-break: break-word;
    color: var(--nk-text);
  }

  .nk-run-mono {
    font-family: var(--nk-font-mono, monospace);
    font-size: 0.79rem;
    word-break: break-all;
  }

  .nk-run-actions {
    gap: 0.45rem;
    padding-top: 0.45rem;
    border-top: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.14));
  }

  .nk-run-conflicts {
    padding: 0.68rem;
    border-radius: 0.75rem;
    background: rgba(245, 158, 11, 0.14);
    color: #fcd34d;
    border: 1px solid rgba(245, 158, 11, 0.35);
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }

  :global(html[data-theme="light"]) .nk-run-conflicts {
    color: #92400e;
    background: rgba(245, 158, 11, 0.12);
  }

  .nk-run-conflict-list {
    margin: 0;
    padding-left: 1.1rem;
    font-size: 0.82rem;
  }

  .nk-run-section {
    border-top: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.16));
    padding-top: 0.6rem;
  }

  .nk-run-table-wrap {
    overflow-x: auto;
    border: none;
    border-radius: 0.65rem;
  }

  .nk-run-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.81rem;
  }

  .nk-run-table th,
  .nk-run-table td {
    text-align: left;
    vertical-align: top;
    padding: 0.46rem 0.5rem;
    border-bottom: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.14));
  }

  .nk-run-table thead th {
    background: transparent;
    color: var(--nk-text-muted);
    font-weight: 600;
    font-size: 0.75rem;
  }

  .nk-run-pill {
    display: inline-block;
    padding: 0.14rem 0.48rem;
    border-radius: 999px;
    font-size: 0.75rem;
    font-weight: 600;
    white-space: nowrap;
  }

  .nk-run-status-succeeded,
  .nk-run-step-succeeded {
    background: rgba(34, 197, 94, 0.16);
    color: #4ade80;
    border: 1px solid rgba(34, 197, 94, 0.32);
  }

  :global(html[data-theme="light"]) .nk-run-status-succeeded,
  :global(html[data-theme="light"]) .nk-run-step-succeeded {
    color: #166534;
    background: rgba(34, 197, 94, 0.12);
  }

  .nk-run-status-failed,
  .nk-run-step-failed {
    background: rgba(239, 68, 68, 0.16);
    color: #fca5a5;
    border: 1px solid rgba(239, 68, 68, 0.34);
  }

  :global(html[data-theme="light"]) .nk-run-status-failed,
  :global(html[data-theme="light"]) .nk-run-step-failed {
    color: #991b1b;
    background: rgba(239, 68, 68, 0.12);
  }

  .nk-run-status-partial_failed,
  .nk-run-status-pending_confirmation,
  .nk-run-step-restore_conflict {
    background: rgba(245, 158, 11, 0.16);
    color: #fcd34d;
    border: 1px solid rgba(245, 158, 11, 0.34);
  }

  :global(html[data-theme="light"]) .nk-run-status-partial_failed,
  :global(html[data-theme="light"]) .nk-run-status-pending_confirmation,
  :global(html[data-theme="light"]) .nk-run-step-restore_conflict {
    color: #92400e;
    background: rgba(245, 158, 11, 0.12);
  }

  .nk-run-status-preparing,
  .nk-run-status-running,
  .nk-run-status-restored,
  .nk-run-step-pending,
  .nk-run-step-running,
  .nk-run-step-restored {
    background: rgba(56, 189, 248, 0.16);
    color: #7dd3fc;
    border: 1px solid rgba(56, 189, 248, 0.32);
  }

  :global(html[data-theme="light"]) .nk-run-status-preparing,
  :global(html[data-theme="light"]) .nk-run-status-running,
  :global(html[data-theme="light"]) .nk-run-status-restored,
  :global(html[data-theme="light"]) .nk-run-step-pending,
  :global(html[data-theme="light"]) .nk-run-step-running,
  :global(html[data-theme="light"]) .nk-run-step-restored {
    color: #0369a1;
    background: rgba(14, 165, 233, 0.12);
  }

  .nk-run-status-canceled,
  .nk-run-step-canceled {
    background: rgba(148, 163, 184, 0.14);
    color: var(--nk-text-muted);
    border: 1px solid rgba(148, 163, 184, 0.24);
  }

  .nk-run-err-text {
    margin-top: 0.2rem;
    color: #fca5a5;
    font-size: 0.77rem;
    word-break: break-word;
  }

  :global(html[data-theme="light"]) .nk-run-err-text {
    color: #b91c1c;
  }
</style>

<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";
  import type { Locale } from "../i18n/index";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface RuntimeAlertDto {
    id: string;
    code: string;
    severity: string;
    title_key: string;
    message: string;
    metric_value: number;
    threshold_value: number;
    triggered_at_ms: number;
    acknowledged: boolean;
  }

  interface RuntimeStatusResponseDto {
    http_latency_ms: { p50: number; p95: number; max: number; sample_count: number };
    error_rate: {
      total_requests: number;
      error_5xx_count: number;
      error_4xx_count: number;
      rate_pct: number;
    };
    save_conflicts: { count: number; last_conflict_at_ms: number | null };
    queue_backlog: {
      pending_count: number;
      running_count: number;
      dead_letter_count: number;
      oldest_pending_age_secs: number;
    };
    model_usage: {
      total_cost_cents: number;
      call_count: number;
      failure_count: number;
      last_failure_at_ms: number | null;
    };
    process_memory: {
      rss_bytes: number;
      rss_mib: number;
      cgroup_limit_bytes: number | null;
    };
    sqlite_lock_waits: {
      busy_wait_count: number;
      max_wait_ms: number;
      wal_size_bytes: number;
      wal_size_mib: number;
    };
    storage: {
      main_db_bytes: number;
      wal_logs_bytes: number;
      fts_index_bytes: number;
      audit_bytes: number;
      attachments_bytes: number;
      staging_bytes: number;
      backups_bytes: number;
      total_used_bytes: number;
      effective_capacity_bytes: number;
      usage_pct: number;
      warning_threshold_pct: number;
      critical_threshold_pct: number;
      reserve_bytes: number;
      readonly_enforced: boolean;
      heavy_jobs_paused: boolean;
    };
    render_duration_ms: { last_ms: number; p95_ms: number; count: number };
    backup_freshness: {
      latest_published_id: string | null;
      latest_published_at_ms: number | null;
      age_secs: number | null;
      sla_max_secs: number;
      stale: boolean;
      healthy: boolean;
    };
    degraded_compute: {
      active: boolean;
      reason: string | null;
      normal_rw_available: boolean;
      restore_available: boolean;
    };
    alerts: RuntimeAlertDto[];
    collected_at_ms: number;
  }

  interface SimulateAnomalyResponseDto {
    ok: boolean;
    kind: string;
    request_id: string;
    alert: RuntimeAlertDto;
    log_seq: number;
  }

  interface SanitizedLogItemDto {
    seq: number;
    timestamp_ms: number;
    level: string;
    request_id: string;
    method: string;
    path: string;
    status: number;
    duration_ms: number;
    actor_uid: string | null;
    component: string;
    message: string;
    sanitized: boolean;
  }

  interface AuditQueryItemDto {
    id: number;
    action: string;
    actor_uid: string;
    actor_type: string;
    target_type: string;
    target_id: string;
    project_uid: string | null;
    request_id: string;
    outcome: string;
    detail_json: string;
    created_at_ms: number;
  }

  let {
    t,
    locale = "zh-CN",
  }: {
    t: Translator;
    locale?: Locale;
  } = $props();

  let statusData = $state<RuntimeStatusResponseDto | null>(null);
  let logs = $state<SanitizedLogItemDto[]>([]);
  let auditItems = $state<AuditQueryItemDto[]>([]);

  let degradedReason = $state("");
  let anomalyKind = $state("model_failure");
  let anomalyDetail = $state("");
  let lastDrillRequestId = $state<string | null>(null);

  let logReqFilter = $state("");
  let logLevelFilter = $state("");

  let auditActorFilter = $state("");
  let auditAgentFilter = $state("");
  let auditProjectFilter = $state("");
  let auditReqFilter = $state("");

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

  function formatTs(ms: number | null | undefined): string {
    if (!ms) return "-";
    try {
      return new Intl.DateTimeFormat(locale, {
        dateStyle: "short",
        timeStyle: "medium",
      }).format(new Date(ms));
    } catch {
      return new Date(ms).toISOString();
    }
  }

  function formatBytes(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
    if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
    return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GiB`;
  }

  function severityLabel(sev: string): string {
    if (sev === "critical") return t("settings.status.severity_critical");
    if (sev === "warning") return t("settings.status.severity_warning");
    return t("settings.status.severity_info");
  }

  function severityStyle(sev: string): string {
    if (sev === "critical") {
      return "display: inline-block; padding: 0.1rem 0.5rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: var(--nk-danger-bg); color: var(--nk-danger); border: 1px solid #fecaca;";
    }
    if (sev === "warning") {
      return "display: inline-block; padding: 0.1rem 0.5rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: #fffbeb; color: #92400e; border: 1px solid #f59e0b;";
    }
    return "display: inline-block; padding: 0.1rem 0.5rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: var(--nk-surface-subtle); color: var(--nk-text); border: 1px solid var(--nk-border);";
  }

  async function loadStatus(): Promise<void> {
    const res = await apiRequest<RuntimeStatusResponseDto>("/api/v1/admin/status");
    statusData = res;
    if (!degradedReason && res.degraded_compute.reason) {
      degradedReason = res.degraded_compute.reason;
    }
  }

  async function loadLogs(): Promise<void> {
    const qs = new URLSearchParams();
    if (logReqFilter.trim()) qs.set("request_id", logReqFilter.trim());
    if (logLevelFilter.trim()) qs.set("level", logLevelFilter.trim());
    qs.set("limit", "50");
    const res = await apiRequest<{ items: SanitizedLogItemDto[]; total: number }>(
      `/api/v1/admin/logs?${qs.toString()}`,
    );
    logs = res.items ?? [];
  }

  async function loadAudit(): Promise<void> {
    const qs = new URLSearchParams();
    if (auditActorFilter.trim()) qs.set("actor_uid", auditActorFilter.trim());
    if (auditAgentFilter.trim()) qs.set("agent_id", auditAgentFilter.trim());
    if (auditProjectFilter.trim()) qs.set("project_uid", auditProjectFilter.trim());
    if (auditReqFilter.trim()) qs.set("request_id", auditReqFilter.trim());
    qs.set("limit", "50");
    const res = await apiRequest<{ items: AuditQueryItemDto[]; total: number }>(
      `/api/v1/admin/audit?${qs.toString()}`,
    );
    auditItems = res.items ?? [];
  }

  async function loadAll(): Promise<void> {
    errorMsg = null;
    try {
      await Promise.all([loadStatus(), loadLogs(), loadAudit()]);
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function handleAckAlert(alertId: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/admin/alerts/${encodeURIComponent(alertId)}/ack`, {
        method: "POST",
        csrf: true,
        body: {},
      });
      infoMsg = t("settings.status.ack_ok");
      await loadStatus();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleToggleDegraded(): Promise<void> {
    if (!statusData) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const nextActive = !statusData.degraded_compute.active;
      await apiRequest("/api/v1/admin/status/degraded-mode", {
        method: "POST",
        csrf: true,
        body: {
          active: nextActive,
          reason: nextActive ? degradedReason.trim() || "manual_storage_protection" : undefined,
        },
      });
      infoMsg = t("settings.status.degraded_updated");
      await loadStatus();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleSimulateAnomaly(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<SimulateAnomalyResponseDto>(
        "/api/v1/admin/status/simulate-anomaly",
        {
          method: "POST",
          csrf: true,
          body: {
            kind: anomalyKind,
            detail: anomalyDetail.trim() || undefined,
          },
        },
      );
      lastDrillRequestId = res.request_id;
      infoMsg = t("settings.status.anomaly_triggered");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function locateByLastRequestId(): Promise<void> {
    if (!lastDrillRequestId) return;
    logReqFilter = lastDrillRequestId;
    auditReqFilter = lastDrillRequestId;
    busy = true;
    errorMsg = null;
    try {
      await Promise.all([loadLogs(), loadAudit()]);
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

<div data-testid="runtime-status-panel">
  <div class="nk-row" style="justify-content: space-between; flex-wrap: wrap; gap: 0.5rem; margin-bottom: 0.75rem;">
    <div>
      <h2 style="margin: 0;">{t("settings.status.title")}</h2>
      <p class="nk-muted" style="margin: 0.25rem 0 0;">{t("settings.status.subtitle")}</p>
    </div>
    <button
      type="button"
      class="nk-button"
      disabled={busy}
      data-testid="status-refresh-btn"
      onclick={() => void loadAll()}
    >
      {t("settings.status.refresh_btn")}
    </button>
  </div>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="status-error">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="status-info">{infoMsg}</div>
  {/if}

  {#if statusData}
    <!-- Active Tiered Alerts & Degraded Compute Protection -->
    <section class="nk-card" style="margin-bottom: 1rem;" data-testid="status-alerts-panel">
      <h3 style="margin-top: 0;">{t("settings.status.alerts_title")}</h3>

      {#if statusData.alerts.length === 0}
        <p class="nk-muted" data-testid="status-alerts-empty">{t("settings.status.alerts_empty")}</p>
      {:else}
        <ul class="nk-list" data-testid="status-alerts-list" style="margin-bottom: 0.85rem;">
          {#each statusData.alerts as alert (alert.id)}
            <li
              class="nk-list-item"
              style="flex-direction: column; align-items: stretch; gap: 0.35rem;"
              data-testid={`status-alert-${alert.id}`}
              data-alert-severity={alert.severity}
            >
              <div class="nk-row" style="justify-content: space-between; flex-wrap: wrap; gap: 0.4rem;">
                <div>
                  <span style={severityStyle(alert.severity)}>{severityLabel(alert.severity)}</span>
                  <strong style="margin-left: 0.4rem;"><code>{alert.code}</code></strong>
                </div>
                {#if alert.acknowledged}
                  <span class="nk-muted">{t("settings.status.acked_badge")}</span>
                {:else}
                  <button
                    type="button"
                    class="nk-button"
                    disabled={busy}
                    data-testid={`status-alert-ack-${alert.id}`}
                    onclick={() => void handleAckAlert(alert.id)}
                  >
                    {t("settings.status.ack_btn")}
                  </button>
                {/if}
              </div>
              <div class="nk-muted" style="font-size: 0.88rem; overflow-wrap: anywhere;">
                {alert.message} · {formatTs(alert.triggered_at_ms)}
              </div>
            </li>
          {/each}
        </ul>
      {/if}

      <!-- Degraded Compute Protection Controls -->
      <div
        style="padding: 0.75rem; border-radius: var(--nk-radius); border: 1px solid var(--nk-border); background: var(--nk-surface-subtle); margin-bottom: 0.85rem;"
        data-testid="status-degraded-panel"
      >
        <div class="nk-row" style="justify-content: space-between; flex-wrap: wrap; gap: 0.45rem; margin-bottom: 0.5rem;">
          <strong>{t("settings.status.degraded_title")}</strong>
          <div class="nk-row" style="flex-wrap: wrap; gap: 0.4rem;">
            <span
              data-testid="status-degraded-badge"
              data-degraded-active={statusData.degraded_compute.active ? "true" : "false"}
              style={statusData.degraded_compute.active
                ? "display: inline-block; padding: 0.1rem 0.55rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: #fffbeb; color: #92400e; border: 1px solid #f59e0b;"
                : "display: inline-block; padding: 0.1rem 0.55rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: var(--nk-success-bg); color: var(--nk-success); border: 1px solid #bbf7d0;"}
            >
              {statusData.degraded_compute.active
                ? t("settings.status.degraded_on")
                : t("settings.status.degraded_off")}
            </span>
            {#if statusData.degraded_compute.normal_rw_available}
              <span
                data-testid="status-degraded-rw-badge"
                style="display: inline-block; padding: 0.1rem 0.55rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: var(--nk-success-bg); color: var(--nk-success); border: 1px solid #bbf7d0;"
              >
                {t("settings.status.degraded_rw_ok")}
              </span>
            {/if}
            {#if statusData.degraded_compute.restore_available}
              <span
                data-testid="status-degraded-restore-badge"
                style="display: inline-block; padding: 0.1rem 0.55rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: var(--nk-success-bg); color: var(--nk-success); border: 1px solid #bbf7d0;"
              >
                {t("settings.status.degraded_restore_ok")}
              </span>
            {/if}
          </div>
        </div>
        <div class="nk-row" style="flex-wrap: wrap; gap: 0.5rem; align-items: flex-end;">
          <div class="nk-field" style="flex: 1; min-width: 14rem; margin-bottom: 0;">
            <label for="nk-deg-reason">{t("settings.status.degraded_reason_label")}</label>
            <input
              id="nk-deg-reason"
              class="nk-input"
              type="text"
              data-testid="status-degraded-reason-input"
              bind:value={degradedReason}
            />
          </div>
          <button
            type="button"
            class={statusData.degraded_compute.active ? "nk-button" : "nk-button nk-button-danger"}
            disabled={busy}
            data-testid="status-degraded-toggle-btn"
            onclick={() => void handleToggleDegraded()}
          >
            {statusData.degraded_compute.active
              ? t("settings.status.degraded_disable_btn")
              : t("settings.status.degraded_enable_btn")}
          </button>
        </div>
      </div>

      <!-- Anomaly Trace Drill Trigger -->
      <form
        onsubmit={(e) => void handleSimulateAnomaly(e)}
        style="padding: 0.75rem; border-radius: var(--nk-radius); border: 1px solid var(--nk-border);"
        data-testid="status-anomaly-form"
      >
        <h4 style="margin-top: 0;">{t("settings.status.anomaly_title")}</h4>
        <div class="nk-row" style="flex-wrap: wrap; gap: 0.5rem; align-items: flex-end;">
          <div class="nk-field" style="min-width: 13rem; margin-bottom: 0;">
            <label for="nk-anom-kind">{t("settings.status.anomaly_kind_label")}</label>
            <select
              id="nk-anom-kind"
              class="nk-input"
              data-testid="status-anomaly-kind-select"
              bind:value={anomalyKind}
            >
              <option value="model_failure">{t("settings.status.anomaly_kind_model_failure")}</option>
              <option value="storage_warning">{t("settings.status.anomaly_kind_storage_warning")}</option>
              <option value="storage_critical">{t("settings.status.anomaly_kind_storage_critical")}</option>
              <option value="save_conflict">{t("settings.status.anomaly_kind_save_conflict")}</option>
              <option value="render_slow">{t("settings.status.anomaly_kind_render_slow")}</option>
              <option value="degraded_compute">{t("settings.status.anomaly_kind_degraded_compute")}</option>
            </select>
          </div>
          <div class="nk-field" style="flex: 1; min-width: 14rem; margin-bottom: 0;">
            <label for="nk-anom-detail">{t("settings.status.anomaly_detail_label")}</label>
            <input
              id="nk-anom-detail"
              class="nk-input"
              type="text"
              data-testid="status-anomaly-detail-input"
              bind:value={anomalyDetail}
            />
          </div>
          <button
            type="submit"
            class="nk-button nk-button-primary"
            disabled={busy}
            data-testid="status-anomaly-trigger-btn"
          >
            {t("settings.status.anomaly_trigger_btn")}
          </button>
        </div>
        {#if lastDrillRequestId}
          <div class="nk-row" style="margin-top: 0.6rem; flex-wrap: wrap; gap: 0.5rem;">
            <span class="nk-muted">
              {t("settings.status.last_req_id")}:
              <code data-testid="status-last-request-id">{lastDrillRequestId}</code>
            </span>
            <button
              type="button"
              class="nk-button"
              disabled={busy}
              data-testid="status-locate-by-req-btn"
              onclick={() => void locateByLastRequestId()}
            >
              {t("settings.status.filter_by_req_btn")}
            </button>
          </div>
        {/if}
      </form>
    </section>

    <!-- 12 PRD §14.3#3 Runtime Metrics Grid -->
    <section class="nk-card" style="margin-bottom: 1rem;">
      <h3 style="margin-top: 0;">{t("settings.status.metrics_title")}</h3>
      <div
        style="display: grid; grid-template-columns: repeat(auto-fit, minmax(13.5rem, 1fr)); gap: 0.65rem;"
        data-testid="status-metrics-grid"
      >
        <div class="nk-list-item" style="flex-direction: column; align-items: flex-start;" data-testid="metric-http-latency">
          <span class="nk-muted">{t("settings.status.metric_http_latency")}</span>
          <strong>
            {`${statusData.http_latency_ms.p50.toFixed(1)} / ${statusData.http_latency_ms.p95.toFixed(1)} / ${statusData.http_latency_ms.max.toFixed(1)}`}
          </strong>
        </div>
        <div class="nk-list-item" style="flex-direction: column; align-items: flex-start;" data-testid="metric-error-rate">
          <span class="nk-muted">{t("settings.status.metric_error_rate")}</span>
          <strong>
            {`${statusData.error_rate.rate_pct.toFixed(2)}% (${statusData.error_rate.error_5xx_count}/${statusData.error_rate.total_requests})`}
          </strong>
        </div>
        <div class="nk-list-item" style="flex-direction: column; align-items: flex-start;" data-testid="metric-save-conflicts">
          <span class="nk-muted">{t("settings.status.metric_save_conflicts")}</span>
          <strong>{statusData.save_conflicts.count}</strong>
        </div>
        <div class="nk-list-item" style="flex-direction: column; align-items: flex-start;" data-testid="metric-queue-backlog">
          <span class="nk-muted">{t("settings.status.metric_queue_backlog")}</span>
          <strong>
            {`${statusData.queue_backlog.pending_count} / ${statusData.queue_backlog.running_count} / ${statusData.queue_backlog.dead_letter_count}`}
          </strong>
        </div>
        <div class="nk-list-item" style="flex-direction: column; align-items: flex-start;" data-testid="metric-model-usage">
          <span class="nk-muted">{t("settings.status.metric_model_usage")}</span>
          <strong>
            {`${statusData.model_usage.call_count} · $${(statusData.model_usage.total_cost_cents / 100).toFixed(2)} (${statusData.model_usage.failure_count})`}
          </strong>
        </div>
        <div class="nk-list-item" style="flex-direction: column; align-items: flex-start;" data-testid="metric-process-memory">
          <span class="nk-muted">{t("settings.status.metric_memory")}</span>
          <strong>{`${statusData.process_memory.rss_mib.toFixed(1)} MiB`}</strong>
        </div>
        <div class="nk-list-item" style="flex-direction: column; align-items: flex-start;" data-testid="metric-sqlite-lock">
          <span class="nk-muted">{t("settings.status.metric_sqlite_lock")}</span>
          <strong>
            {`${statusData.sqlite_lock_waits.busy_wait_count} · ${statusData.sqlite_lock_waits.wal_size_mib.toFixed(2)} MiB`}
          </strong>
        </div>
        <div class="nk-list-item" style="flex-direction: column; align-items: flex-start;" data-testid="metric-render-duration">
          <span class="nk-muted">{t("settings.status.metric_render_dur")}</span>
          <strong>
            {`${statusData.render_duration_ms.last_ms.toFixed(1)} / ${statusData.render_duration_ms.p95_ms.toFixed(1)} (${statusData.render_duration_ms.count})`}
          </strong>
        </div>
        <div class="nk-list-item" style="flex-direction: column; align-items: flex-start;" data-testid="metric-backup-freshness">
          <span class="nk-muted">{t("settings.status.metric_backup_fresh")}</span>
          <strong>
            {statusData.backup_freshness.stale
              ? t("settings.status.backup_stale")
              : t("settings.status.backup_fresh_ok")}
          </strong>
        </div>
        <div class="nk-list-item" style="flex-direction: column; align-items: flex-start;" data-testid="metric-degraded-compute">
          <span class="nk-muted">{t("settings.status.metric_degraded")}</span>
          <strong>
            {statusData.degraded_compute.active
              ? t("settings.status.degraded_on")
              : t("settings.status.degraded_off")}
          </strong>
        </div>
        <div class="nk-list-item" style="flex-direction: column; align-items: flex-start;" data-testid="metric-storage-usage">
          <span class="nk-muted">{t("settings.status.metric_storage_pct")}</span>
          <strong>{`${statusData.storage.usage_pct.toFixed(1)}%`}</strong>
        </div>
        <div class="nk-list-item" style="flex-direction: column; align-items: flex-start;" data-testid="metric-active-alerts">
          <span class="nk-muted">{t("settings.status.metric_active_alerts")}</span>
          <strong>{statusData.alerts.length}</strong>
        </div>
      </div>
    </section>

    <!-- 7-Part PRD §13.4#13 Storage Breakdown -->
    <section class="nk-card" style="margin-bottom: 1rem;" data-testid="status-storage-breakdown">
      <h3 style="margin-top: 0;">{t("settings.status.storage_title")}</h3>
      <div
        style="height: 0.75rem; width: 100%; border-radius: 999px; background: var(--nk-surface-subtle); border: 1px solid var(--nk-border); overflow: hidden; margin-bottom: 0.65rem;"
      >
        <div
          style={`height: 100%; width: ${Math.min(100, Math.max(0, statusData.storage.usage_pct))}%; background: ${
            statusData.storage.usage_pct >= statusData.storage.critical_threshold_pct
              ? "var(--nk-danger)"
              : statusData.storage.usage_pct >= statusData.storage.warning_threshold_pct
                ? "#d97706"
                : "var(--nk-primary)"
          };`}
        ></div>
      </div>
      <div class="nk-muted" style="font-size: 0.88rem; margin-bottom: 0.65rem;">
        {t("settings.status.storage_total")}:
        <strong>{`${formatBytes(statusData.storage.total_used_bytes)} / ${formatBytes(statusData.storage.effective_capacity_bytes)} (${statusData.storage.usage_pct.toFixed(1)}%)`}</strong>
        · {t("settings.status.storage_reserve")}: {formatBytes(statusData.storage.reserve_bytes)}
        {#if statusData.storage.heavy_jobs_paused}
          · <strong>{t("settings.status.storage_heavy_paused")}</strong>
        {/if}
        {#if statusData.storage.readonly_enforced}
          · <strong>{t("settings.status.storage_readonly")}</strong>
        {/if}
      </div>
      <div style="display: grid; grid-template-columns: repeat(auto-fit, minmax(12rem, 1fr)); gap: 0.45rem; font-size: 0.88rem;">
        <div class="nk-list-item" data-testid="storage-part-main-db">
          <span>{t("settings.status.storage_main_db")}</span>
          <strong>{formatBytes(statusData.storage.main_db_bytes)}</strong>
        </div>
        <div class="nk-list-item" data-testid="storage-part-wal">
          <span>{t("settings.status.storage_wal")}</span>
          <strong>{formatBytes(statusData.storage.wal_logs_bytes)}</strong>
        </div>
        <div class="nk-list-item" data-testid="storage-part-fts">
          <span>{t("settings.status.storage_fts")}</span>
          <strong>{formatBytes(statusData.storage.fts_index_bytes)}</strong>
        </div>
        <div class="nk-list-item" data-testid="storage-part-audit">
          <span>{t("settings.status.storage_audit")}</span>
          <strong>{formatBytes(statusData.storage.audit_bytes)}</strong>
        </div>
        <div class="nk-list-item" data-testid="storage-part-attachments">
          <span>{t("settings.status.storage_attachments")}</span>
          <strong>{formatBytes(statusData.storage.attachments_bytes)}</strong>
        </div>
        <div class="nk-list-item" data-testid="storage-part-staging">
          <span>{t("settings.status.storage_staging")}</span>
          <strong>{formatBytes(statusData.storage.staging_bytes)}</strong>
        </div>
        <div class="nk-list-item" data-testid="storage-part-backups">
          <span>{t("settings.status.storage_backups")}</span>
          <strong>{formatBytes(statusData.storage.backups_bytes)}</strong>
        </div>
      </div>
    </section>
  {/if}

  <!-- Sanitized Logs & Trace Locator -->
  <section class="nk-card" style="margin-bottom: 1rem;" data-testid="status-logs-panel">
    <h3 style="margin-top: 0;">{t("settings.status.logs_title")}</h3>
    <form
      onsubmit={(e) => {
        e.preventDefault();
        void loadLogs();
      }}
      class="nk-row"
      style="flex-wrap: wrap; gap: 0.5rem; align-items: flex-end; margin-bottom: 0.75rem;"
    >
      <div class="nk-field" style="flex: 1; min-width: 13rem; margin-bottom: 0;">
        <label for="nk-log-req">{t("settings.status.logs_req_filter")}</label>
        <input
          id="nk-log-req"
          class="nk-input"
          type="text"
          data-testid="logs-req-filter-input"
          bind:value={logReqFilter}
        />
      </div>
      <div class="nk-field" style="min-width: 10rem; margin-bottom: 0;">
        <label for="nk-log-lvl">{t("settings.status.logs_level_filter")}</label>
        <select
          id="nk-log-lvl"
          class="nk-input"
          data-testid="logs-level-filter-select"
          bind:value={logLevelFilter}
        >
          <option value="">{t("settings.status.logs_level_all")}</option>
          <option value="info">{t("settings.status.severity_info")}</option>
          <option value="warn">{t("settings.status.severity_warning")}</option>
          <option value="error">{t("settings.status.severity_critical")}</option>
        </select>
      </div>
      <button type="submit" class="nk-button nk-button-primary" disabled={busy} data-testid="logs-search-btn">
        {t("settings.status.logs_search_btn")}
      </button>
    </form>

    {#if logs.length === 0}
      <p class="nk-muted" data-testid="status-logs-empty">{t("settings.status.logs_empty")}</p>
    {:else}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div
        style="overflow-x: auto;"
        role="region"
        aria-label={t("settings.status.logs_region_label")}
        tabindex="0"
      >
        <table style="width: 100%; border-collapse: collapse; font-size: 0.85rem;" data-testid="status-logs-table">
          <thead>
            <tr>
              <th style="text-align: left; padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{t("settings.status.col_time")}</th>
              <th style="text-align: left; padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{t("settings.status.col_level")}</th>
              <th style="text-align: left; padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{t("settings.status.col_req_id")}</th>
              <th style="text-align: left; padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{t("settings.status.col_method_path")}</th>
              <th style="text-align: left; padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{t("settings.status.col_status")}</th>
              <th style="text-align: left; padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{t("settings.status.col_duration")}</th>
              <th style="text-align: left; padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{t("settings.status.col_message")}</th>
            </tr>
          </thead>
          <tbody>
            {#each logs as item (item.seq)}
              <tr data-testid={`log-row-${item.seq}`}>
                <td style="padding: 0.35rem; border-bottom: 1px solid var(--nk-border); white-space: nowrap;">{formatTs(item.timestamp_ms)}</td>
                <td style="padding: 0.35rem; border-bottom: 1px solid var(--nk-border);"><code>{item.level}</code></td>
                <td style="padding: 0.35rem; border-bottom: 1px solid var(--nk-border);"><code>{item.request_id}</code></td>
                <td style="padding: 0.35rem; border-bottom: 1px solid var(--nk-border);"><code>{`${item.method} ${item.path}`}</code></td>
                <td style="padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{item.status}</td>
                <td style="padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{`${item.duration_ms.toFixed(1)} ms`}</td>
                <td style="padding: 0.35rem; border-bottom: 1px solid var(--nk-border); overflow-wrap: anywhere;">{item.message}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  </section>

  <!-- Multi-Dimensional Security Audit Explorer -->
  <section class="nk-card" data-testid="status-audit-panel">
    <h3 style="margin-top: 0;">{t("settings.status.audit_title")}</h3>
    <form
      onsubmit={(e) => {
        e.preventDefault();
        void loadAudit();
      }}
      class="nk-row"
      style="flex-wrap: wrap; gap: 0.5rem; align-items: flex-end; margin-bottom: 0.75rem;"
    >
      <div class="nk-field" style="flex: 1; min-width: 10rem; margin-bottom: 0;">
        <label for="nk-aud-actor">{t("settings.status.audit_actor_filter")}</label>
        <input
          id="nk-aud-actor"
          class="nk-input"
          type="text"
          data-testid="audit-actor-filter-input"
          bind:value={auditActorFilter}
        />
      </div>
      <div class="nk-field" style="flex: 1; min-width: 10rem; margin-bottom: 0;">
        <label for="nk-aud-agent">{t("settings.status.audit_agent_filter")}</label>
        <input
          id="nk-aud-agent"
          class="nk-input"
          type="text"
          data-testid="audit-agent-filter-input"
          bind:value={auditAgentFilter}
        />
      </div>
      <div class="nk-field" style="flex: 1; min-width: 10rem; margin-bottom: 0;">
        <label for="nk-aud-proj">{t("settings.status.audit_project_filter")}</label>
        <input
          id="nk-aud-proj"
          class="nk-input"
          type="text"
          data-testid="audit-project-filter-input"
          bind:value={auditProjectFilter}
        />
      </div>
      <div class="nk-field" style="flex: 1; min-width: 11rem; margin-bottom: 0;">
        <label for="nk-aud-req">{t("settings.status.audit_req_filter")}</label>
        <input
          id="nk-aud-req"
          class="nk-input"
          type="text"
          data-testid="audit-req-filter-input"
          bind:value={auditReqFilter}
        />
      </div>
      <button type="submit" class="nk-button nk-button-primary" disabled={busy} data-testid="audit-search-btn">
        {t("settings.status.audit_search_btn")}
      </button>
    </form>

    {#if auditItems.length === 0}
      <p class="nk-muted" data-testid="status-audit-empty">{t("settings.status.audit_empty")}</p>
    {:else}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div
        style="overflow-x: auto;"
        role="region"
        aria-label={t("settings.status.audit_region_label")}
        tabindex="0"
      >
        <table style="width: 100%; border-collapse: collapse; font-size: 0.85rem;" data-testid="status-audit-table">
          <thead>
            <tr>
              <th style="text-align: left; padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{t("settings.status.col_time")}</th>
              <th style="text-align: left; padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{t("settings.status.col_action")}</th>
              <th style="text-align: left; padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{t("settings.status.col_actor")}</th>
              <th style="text-align: left; padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{t("settings.status.col_target")}</th>
              <th style="text-align: left; padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{t("settings.status.col_req_id")}</th>
              <th style="text-align: left; padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{t("settings.status.col_outcome")}</th>
              <th style="text-align: left; padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{t("settings.status.col_detail")}</th>
            </tr>
          </thead>
          <tbody>
            {#each auditItems as item (item.id)}
              <tr data-testid={`audit-row-${item.id}`}>
                <td style="padding: 0.35rem; border-bottom: 1px solid var(--nk-border); white-space: nowrap;">{formatTs(item.created_at_ms)}</td>
                <td style="padding: 0.35rem; border-bottom: 1px solid var(--nk-border);"><code>{item.action}</code></td>
                <td style="padding: 0.35rem; border-bottom: 1px solid var(--nk-border);"><code>{`${item.actor_type}:${item.actor_uid}`}</code></td>
                <td style="padding: 0.35rem; border-bottom: 1px solid var(--nk-border);"><code>{item.target_id || "-"}</code></td>
                <td style="padding: 0.35rem; border-bottom: 1px solid var(--nk-border);"><code>{item.request_id}</code></td>
                <td style="padding: 0.35rem; border-bottom: 1px solid var(--nk-border);">{item.outcome}</td>
                <td style="padding: 0.35rem; border-bottom: 1px solid var(--nk-border); overflow-wrap: anywhere;">{item.detail_json}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  </section>
</div>

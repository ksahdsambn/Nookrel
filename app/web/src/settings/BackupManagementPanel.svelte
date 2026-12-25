<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, setCsrfToken, type ApiError, type SessionUser } from "../api/client";
  import type { Locale } from "../i18n/index";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface BackupConfigDto {
    backup_dir: string;
    replication_target_dir: string;
    offline_export_dir: string;
    retention_days: number;
    full_interval_hours: number;
    incremental_interval_mins: number;
    require_replication: boolean;
    active_key_version: number;
    updated_by_uid: string;
    updated_at_ms: number;
  }

  interface BackupRecoveryPointDto {
    backup_id: string;
    kind: string;
    status: string;
    baseline_id: string;
    parent_id?: string | null;
    format_version: string;
    key_version: number;
    commit_seq: number;
    db_data_version: number;
    sqlite_version: string;
    auth_generation: number;
    object_count: number;
    changed_block_count: number;
    tombstone_count: number;
    compressed_bytes: number;
    manifest_sha256: string;
    replication_target: string;
    replication_verified: boolean;
    missing_objects: string[];
    error_message: string;
    started_at_ms: number;
    finished_at_ms?: number | null;
    expires_at_ms: number;
    elapsed_ms: number;
  }

  interface BackupChainStatusDto {
    healthy: boolean;
    published_count: number;
    failed_count: number;
    latest_published_id?: string | null;
    latest_full_id?: string | null;
    latest_published_at_ms?: number | null;
    active_key_version: number;
    retention_days: number;
    replication_target_dir: string;
  }

  interface BackupListResponse {
    points: BackupRecoveryPointDto[];
    chain_status: BackupChainStatusDto;
    config: BackupConfigDto;
  }

  interface BackupVerifyReportDto {
    ok: boolean;
    backup_id: string;
    baseline_id: string;
    chain_ids: string[];
    verified_blocks: number;
    verified_blobs: number;
    replication_verified: boolean;
    manifest_sha256: string;
    reconstructed_db_sha256: string;
    errors: string[];
  }

  interface OfflineExportSummaryDto {
    export_id: string;
    backup_id: string;
    baseline_id: string;
    archive_path: string;
    manifest_path: string;
    archive_sha256: string;
    manifest_sha256: string;
    manifest?: { key_material_embedded?: boolean };
  }

  interface RestoreDrillReportDto {
    ok: boolean;
    restore_id: string;
    backup_id: string;
    baseline_id: string;
    members_checked: number;
    permissions_checked: number;
    records_checked: number;
    references_checked: number;
    attachments_checked: number;
    formulas_checked: number;
    missing_objects: string[];
    errors: string[];
    verified_at_ms: number;
  }

  interface DisabledAccountEntry {
    user_id: number;
    user_uid: string;
    username: string;
    reason: string;
    verified?: boolean;
  }

  interface RestoreInvalidatedCounts {
    sessions: number;
    invitations: number;
    reset_links: number;
    api_keys: number;
    agent_web_passwords: number;
    oauth_delegations: number;
    queued_jobs: number;
  }

  interface RestoreExecuteResponse {
    ok: boolean;
    restore_id: string;
    backup_id: string;
    pre_restore_backup_id: string;
    previous_auth_generation: number;
    new_auth_generation: number;
    owner_recovery_code: string;
    quarantine_active: boolean;
    invalidated: RestoreInvalidatedCounts;
    disabled_accounts: DisabledAccountEntry[];
    paused_outbound: {
      models: number;
      webhooks: number;
      automations: number;
    };
    audit_preserved_count: number;
    fts_rebuilt: boolean;
  }

  interface OutboundItemEntry {
    id: string;
    name: string;
    kind: string;
    confirmed?: boolean;
  }

  interface RestoreHistoryEntry {
    restore_id: string;
    mode: string;
    status: string;
    backup_id: string;
    pre_restore_backup_id?: string | null;
    new_auth_generation: number;
    started_at_ms: number;
    finished_at_ms?: number | null;
  }

  interface RestoreStatusResponse {
    quarantine_active: boolean;
    owner_recovered: boolean;
    latest_restore_id?: string | null;
    backup_id?: string | null;
    pre_restore_backup_id?: string | null;
    auth_generation: number;
    disabled_accounts: DisabledAccountEntry[];
    paused_outbound: {
      models: OutboundItemEntry[];
      webhooks: OutboundItemEntry[];
      automations: OutboundItemEntry[];
    };
    fts_rebuilt: boolean;
    history: RestoreHistoryEntry[];
  }

  let {
    t,
    locale = "zh-CN",
    user,
    onRefreshStatus,
  }: {
    t: Translator;
    locale?: Locale;
    user: SessionUser;
    onRefreshStatus: () => Promise<void>;
  } = $props();

  let points = $state<BackupRecoveryPointDto[]>([]);
  let chainStatus = $state<BackupChainStatusDto | null>(null);
  let cfgBackupDir = $state("");
  let cfgReplicationDir = $state("");
  let cfgOfflineDir = $state("");
  let cfgRetentionDays = $state(30);
  let cfgFullHours = $state(24);
  let cfgIncMins = $state(30);
  let cfgRequireRepl = $state(false);

  let verifyReport = $state<BackupVerifyReportDto | null>(null);
  let offlineExportResult = $state<OfflineExportSummaryDto | null>(null);
  let drillReport = $state<RestoreDrillReportDto | null>(null);

  let restoreTargetBackupId = $state<string | null>(null);
  let restoreConfirmPhrase = $state("RESTORE");
  let restoreExecution = $state<RestoreExecuteResponse | null>(null);

  let recoverUser = $state("");
  let recoverCode = $state("");
  let recoverNewPwd = $state("");

  let restoreStatus = $state<RestoreStatusResponse | null>(null);
  let tempPasswords = $state<Record<string, string>>({});

  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  $effect(() => {
    if (!recoverUser && user?.username) {
      recoverUser = user.username;
    }
  });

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
        timeStyle: "short",
      }).format(new Date(ms));
    } catch {
      return new Date(ms).toISOString();
    }
  }

  function outboundId(item: OutboundItemEntry): string {
    return item.id;
  }

  function outboundLabel(item: OutboundItemEntry): string {
    return item.name || item.id;
  }

  function accountKey(acct: DisabledAccountEntry): string {
    return String(acct.user_uid ?? acct.user_id);
  }

  function setTempPwd(key: string, val: string): void {
    tempPasswords = { ...tempPasswords, [key]: val };
  }

  async function loadBackups(): Promise<void> {
    const res = await apiRequest<BackupListResponse>("/api/v1/admin/backups");
    points = res.points ?? [];
    chainStatus = res.chain_status ?? null;
    if (res.config) {
      cfgBackupDir = res.config.backup_dir;
      cfgReplicationDir = res.config.replication_target_dir;
      cfgOfflineDir = res.config.offline_export_dir;
      cfgRetentionDays = res.config.retention_days;
      cfgFullHours = res.config.full_interval_hours;
      cfgIncMins = res.config.incremental_interval_mins;
      cfgRequireRepl = res.config.require_replication;
    }
  }

  async function loadRestoreStatus(): Promise<void> {
    try {
      restoreStatus = await apiRequest<RestoreStatusResponse>(
        "/api/v1/admin/backups/restore/status",
      );
    } catch {
      // If session is invalidated right after restore, keep recovery UI active.
    }
  }

  async function loadAll(): Promise<void> {
    errorMsg = null;
    try {
      await Promise.all([loadBackups(), loadRestoreStatus()]);
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function handleSaveConfig(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<BackupConfigDto>("/api/v1/admin/backups/config", {
        method: "PUT",
        csrf: true,
        body: {
          backup_dir: cfgBackupDir.trim() || undefined,
          replication_target_dir: cfgReplicationDir.trim(),
          offline_export_dir: cfgOfflineDir.trim() || undefined,
          retention_days: Number(cfgRetentionDays),
          full_interval_hours: Number(cfgFullHours),
          incremental_interval_mins: Number(cfgIncMins),
          require_replication: cfgRequireRepl,
        },
      });
      infoMsg = t("settings.backup.cfg_saved");
      await loadBackups();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleRunBackup(kind: "full" | "incremental"): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<BackupRecoveryPointDto>("/api/v1/admin/backups/run", {
        method: "POST",
        csrf: true,
        body: { kind },
      });
      infoMsg = kind === "full" ? t("settings.backup.full_done") : t("settings.backup.inc_done");
      await loadBackups();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handlePrune(): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest("/api/v1/admin/backups/prune", {
        method: "POST",
        csrf: true,
        body: {},
      });
      infoMsg = t("settings.backup.prune_done");
      await loadBackups();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleVerify(backupId: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      verifyReport = await apiRequest<BackupVerifyReportDto>(
        `/api/v1/admin/backups/${encodeURIComponent(backupId)}/verify`,
        { method: "POST", csrf: true, body: {} },
      );
      infoMsg = verifyReport.ok ? t("settings.backup.verify_ok") : t("settings.backup.verify_fail");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleOfflineExport(backupId: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      offlineExportResult = await apiRequest<OfflineExportSummaryDto>(
        `/api/v1/admin/backups/${encodeURIComponent(backupId)}/offline-export`,
        { method: "POST", csrf: true, body: {} },
      );
      infoMsg = t("settings.backup.offline_done");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleRestoreDrill(backupId: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      drillReport = await apiRequest<RestoreDrillReportDto>(
        `/api/v1/admin/backups/${encodeURIComponent(backupId)}/restore-drill`,
        { method: "POST", csrf: true, body: {} },
      );
      infoMsg = drillReport.ok ? t("settings.backup.drill_ok") : t("settings.backup.drill_fail");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleExecuteRestore(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!restoreTargetBackupId) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<RestoreExecuteResponse>(
        `/api/v1/admin/backups/${encodeURIComponent(restoreTargetBackupId)}/restore-execute`,
        {
          method: "POST",
          csrf: true,
          body: { confirm_phrase: restoreConfirmPhrase.trim() || "RESTORE" },
        },
      );
      restoreExecution = res;
      restoreTargetBackupId = null;
      recoverUser = user.username;
      recoverCode = res.owner_recovery_code;
      recoverNewPwd = "";
      infoMsg = t("settings.backup.restore_executed_title");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleOwnerRecover(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{ csrf_token?: string }>(
        "/api/v1/admin/backups/restore/owner-recover",
        {
          method: "POST",
          body: {
            username_or_email: recoverUser.trim(),
            recovery_code: recoverCode.trim(),
            new_password: recoverNewPwd.trim() || undefined,
          },
        },
      );
      if (res.csrf_token) {
        setCsrfToken(res.csrf_token);
      }
      recoverNewPwd = "";
      await onRefreshStatus();
      await loadAll();
      infoMsg = t("settings.backup.owner_recover_ok");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleVerifyAccount(acct: DisabledAccountEntry): Promise<void> {
    const key = accountKey(acct);
    const pwd = (tempPasswords[key] ?? "").trim();
    if (!pwd) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest("/api/v1/admin/backups/restore/verify-account", {
        method: "POST",
        csrf: true,
        body: {
          user_id: acct.user_id,
          new_temporary_password: pwd,
        },
      });
      setTempPwd(key, "");
      infoMsg = t("settings.backup.verify_account_ok");
      await loadRestoreStatus();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleConfirmOutbound(
    kind: "models" | "webhooks" | "automations",
    id: string,
  ): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest("/api/v1/admin/backups/restore/confirm-outbound", {
        method: "POST",
        csrf: true,
        body: { kind, id },
      });
      infoMsg = t("settings.backup.confirm_outbound_ok");
      await loadRestoreStatus();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleExitQuarantine(): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest("/api/v1/admin/backups/restore/exit-quarantine", {
        method: "POST",
        csrf: true,
        body: {},
      });
      infoMsg = t("settings.backup.exit_quarantine_ok");
      await loadRestoreStatus();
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

<div data-testid="backup-management-panel">
  <div class="nk-row" style="justify-content: space-between; flex-wrap: wrap; gap: 0.5rem; margin-bottom: 0.75rem;">
    <div>
      <h2 style="margin: 0;">{t("settings.backup.title")}</h2>
      <p class="nk-muted" style="margin: 0.25rem 0 0;">{t("settings.backup.subtitle")}</p>
    </div>
    <div class="nk-row" style="flex-wrap: wrap; gap: 0.45rem;">
      <button
        type="button"
        class="nk-button nk-button-primary"
        disabled={busy}
        data-testid="backup-run-full-btn"
        onclick={() => void handleRunBackup("full")}
      >
        {t("settings.backup.run_full_btn")}
      </button>
      <button
        type="button"
        class="nk-button"
        disabled={busy}
        data-testid="backup-run-inc-btn"
        onclick={() => void handleRunBackup("incremental")}
      >
        {t("settings.backup.run_inc_btn")}
      </button>
      <button
        type="button"
        class="nk-button"
        disabled={busy}
        data-testid="backup-prune-btn"
        onclick={() => void handlePrune()}
      >
        {t("settings.backup.prune_btn")}
      </button>
      <button
        type="button"
        class="nk-button"
        disabled={busy}
        data-testid="backup-refresh-btn"
        onclick={() => void loadAll()}
      >
        {t("settings.backup.refresh_btn")}
      </button>
    </div>
  </div>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="backup-error">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="backup-info">{infoMsg}</div>
  {/if}

  <!-- Post-Restore Execution Receipt + Inline Owner Local Recovery -->
  {#if restoreExecution}
    <section
      class="nk-card"
      style="border: 2px solid #f59e0b; background: var(--nk-surface-elevated); margin-bottom: 1rem;"
      data-testid="restore-executed-panel"
    >
      <h3 style="margin-top: 0; color: var(--nk-warning, #f59e0b);">{t("settings.backup.restore_executed_title")}</h3>
      <div style="font-size: 0.92rem; display: grid; gap: 0.35rem; margin-bottom: 0.85rem; color: var(--nk-text);">
        <div data-testid="restore-pre-backup-id">
          <strong>{t("settings.backup.restore_pre_backup")}:</strong>
          <code>{restoreExecution.pre_restore_backup_id}</code>
        </div>
        <div data-testid="restore-gen-summary">
          <strong>{t("settings.backup.restore_gen_bumped")}:</strong>
          <code>{restoreExecution.previous_auth_generation}</code> →
          <code>{restoreExecution.new_auth_generation}</code>
        </div>
        <div>
          <strong>{t("settings.backup.restore_audit_preserved")}:</strong>
          {restoreExecution.audit_preserved_count} ·
          <strong>{t("settings.backup.restore_fts_rebuilt")}:</strong>
          {restoreExecution.fts_rebuilt ? t("settings.backup.fts_ok") : t("settings.backup.fts_pending")}
        </div>
        <div data-testid="restore-invalidated-summary">
          <strong>{t("settings.backup.invalidated_summary")}:</strong>
          {t("settings.backup.inv_sessions")}: {restoreExecution.invalidated.sessions} ·
          {t("settings.backup.inv_invites")}: {restoreExecution.invalidated.invitations} ·
          {t("settings.backup.inv_resets")}: {restoreExecution.invalidated.reset_links} ·
          {t("settings.backup.inv_api_keys")}: {restoreExecution.invalidated.api_keys} ·
          {t("settings.backup.inv_agent_pwds")}: {restoreExecution.invalidated.agent_web_passwords} ·
          {t("settings.backup.inv_oauth")}: {restoreExecution.invalidated.oauth_delegations} ·
          {t("settings.backup.inv_jobs")}: {restoreExecution.invalidated.queued_jobs}
        </div>
        <div style="padding: 0.55rem; background: var(--nk-surface); border: 1px solid #f59e0b; border-radius: var(--nk-radius);">
          <div><strong>{t("settings.backup.recovery_code_label")}</strong></div>
          <code
            style="display: block; margin-top: 0.25rem; word-break: break-all; font-size: 0.95rem;"
            data-testid="owner-recovery-code"
          >
            {restoreExecution.owner_recovery_code}
          </code>
        </div>
      </div>

      <form
        onsubmit={(e) => void handleOwnerRecover(e)}
        style="padding: 0.75rem; background: var(--nk-surface); border: 1px solid var(--nk-border); border-radius: var(--nk-radius); max-width: 30rem;"
        data-testid="owner-recovery-form"
      >
        <h3 style="margin-top: 0; font-size: 1rem;">{t("settings.backup.owner_recover_title")}</h3>
        <p class="nk-muted" style="margin-top: 0; font-size: 0.88rem;">
          {t("settings.backup.owner_recover_subtitle")}
        </p>
        <div class="nk-field">
          <label for="nk-rec-user">{t("settings.backup.owner_recover_user")}</label>
          <input
            id="nk-rec-user"
            class="nk-input"
            type="text"
            required
            data-testid="owner-recover-user-input"
            bind:value={recoverUser}
          />
        </div>
        <div class="nk-field">
          <label for="nk-rec-code">{t("settings.backup.owner_recover_code")}</label>
          <input
            id="nk-rec-code"
            class="nk-input"
            type="text"
            required
            data-testid="owner-recover-code-input"
            bind:value={recoverCode}
          />
        </div>
        <div class="nk-field">
          <label for="nk-rec-pwd">{t("settings.backup.owner_recover_pwd")}</label>
          <input
            id="nk-rec-pwd"
            class="nk-input"
            type="password"
            autocomplete="new-password"
            data-testid="owner-recover-pwd-input"
            bind:value={recoverNewPwd}
          />
        </div>
        <button
          type="submit"
          class="nk-button nk-button-primary"
          disabled={busy}
          data-testid="owner-recover-submit-btn"
        >
          {t("settings.backup.owner_recover_btn")}
        </button>
      </form>
    </section>
  {/if}

  <!-- Quarantine & Post-Restore Review Panel -->
  {#if restoreStatus && (restoreStatus.quarantine_active || restoreStatus.latest_restore_id)}
    <section
      class="nk-card"
      style="margin-bottom: 1rem;"
      data-testid="restore-quarantine-panel"
      data-quarantine-active={restoreStatus.quarantine_active ? "true" : "false"}
    >
      <div class="nk-row" style="justify-content: space-between; flex-wrap: wrap; gap: 0.5rem;">
        <h3 style="margin: 0;">{t("settings.backup.quarantine_title")}</h3>
        <span
          style={restoreStatus.quarantine_active
            ? "display: inline-block; padding: 0.15rem 0.6rem; border-radius: 999px; font-size: 0.82rem; font-weight: 600; background: var(--nk-warning-bg); color: var(--nk-warning); border: 1px solid var(--nk-warning);"
            : "display: inline-block; padding: 0.15rem 0.6rem; border-radius: 999px; font-size: 0.82rem; font-weight: 600; background: var(--nk-success-bg); color: var(--nk-success); border: 1px solid #bbf7d0;"}
        >
          {restoreStatus.quarantine_active
            ? t("settings.backup.quarantine_active")
            : t("settings.backup.quarantine_cleared")}
        </span>
      </div>
      <p class="nk-muted" style="margin-top: 0.35rem;">{t("settings.backup.quarantine_notice")}</p>
      <div class="nk-muted" style="font-size: 0.88rem; margin-bottom: 0.75rem;">
        <span data-testid="quarantine-pre-backup">
          {t("settings.backup.restore_pre_backup")}:
          <code>{restoreStatus.pre_restore_backup_id ?? t("settings.backup.none")}</code>
        </span>
        ·
        <span data-testid="quarantine-auth-gen">
          {t("settings.backup.auth_gen_label")}: <code>{restoreStatus.auth_generation}</code>
        </span>
        ·
        <span data-testid="quarantine-fts-status">
          {t("settings.backup.restore_fts_rebuilt")}:
          {restoreStatus.fts_rebuilt ? t("settings.backup.fts_ok") : t("settings.backup.fts_pending")}
        </span>
      </div>

      <!-- Disabled Accounts Review -->
      <h4 style="margin-bottom: 0.4rem;">{t("settings.backup.disabled_accounts_title")}</h4>
      {#if restoreStatus.disabled_accounts.length === 0}
        <p class="nk-muted">{t("settings.backup.disabled_accounts_empty")}</p>
      {:else}
        <ul class="nk-list" data-testid="disabled-accounts-list" style="margin-bottom: 0.85rem;">
          {#each restoreStatus.disabled_accounts as acct (accountKey(acct))}
            {@const key = accountKey(acct)}
            <li
              class="nk-list-item"
              style="flex-direction: column; align-items: stretch; gap: 0.4rem;"
              data-testid={`disabled-account-row-${acct.username}`}
              data-account-verified={acct.verified ? "true" : "false"}
            >
              <div class="nk-row" style="justify-content: space-between; flex-wrap: wrap; gap: 0.4rem;">
                <div>
                  <strong>{acct.username}</strong>
                  <span class="nk-muted"> · {acct.reason}</span>
                </div>
                {#if acct.verified}
                  <span
                    style="display: inline-block; padding: 0.1rem 0.5rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: var(--nk-success-bg); color: var(--nk-success); border: 1px solid #bbf7d0;"
                  >
                    {t("settings.backup.badge_verified")}
                  </span>
                {/if}
              </div>
              {#if !acct.verified}
                <div class="nk-row" style="flex-wrap: wrap; gap: 0.45rem;">
                  <label class="nk-sr-only" for={`nk-tpwd-${key}`}>
                    {t("settings.backup.temp_pwd_label")}
                  </label>
                  <input
                    id={`nk-tpwd-${key}`}
                    class="nk-input"
                    style="width: 16rem;"
                    type="password"
                    autocomplete="new-password"
                    placeholder={t("settings.backup.temp_pwd_label")}
                    data-testid={`verify-account-pwd-${acct.username}`}
                    value={tempPasswords[key] ?? ""}
                    oninput={(e) => setTempPwd(key, (e.currentTarget as HTMLInputElement).value)}
                  />
                  <button
                    type="button"
                    class="nk-button nk-button-primary"
                    disabled={busy || !(tempPasswords[key] ?? "").trim()}
                    data-testid={`verify-account-btn-${acct.username}`}
                    onclick={() => void handleVerifyAccount(acct)}
                  >
                    {t("settings.backup.verify_account_btn")}
                  </button>
                </div>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}

      <!-- Paused Outbound Capabilities -->
      <h4 style="margin-bottom: 0.4rem;">{t("settings.backup.paused_outbound_title")}</h4>
      <div style="display: grid; gap: 0.65rem; margin-bottom: 0.85rem;" data-testid="paused-outbound-panel">
        <div>
          <strong>{t("settings.backup.paused_models")}</strong>
          {#if restoreStatus.paused_outbound.models.length === 0}
            <span class="nk-muted"> · {t("settings.backup.paused_empty")}</span>
          {:else}
            <ul class="nk-list" data-testid="paused-models-list" style="margin-top: 0.3rem;">
              {#each restoreStatus.paused_outbound.models as m (outboundId(m))}
                {@const id = outboundId(m)}
                <li class="nk-list-item" data-outbound-confirmed={m.confirmed ? "true" : "false"}>
                  <span>{outboundLabel(m)} <code class="nk-muted">{id}</code></span>
                  {#if m.confirmed}
                    <span class="nk-muted">{t("settings.backup.badge_confirmed")}</span>
                  {:else}
                    <button
                      type="button"
                      class="nk-button"
                      disabled={busy}
                      data-testid={`confirm-outbound-models-${id}`}
                      onclick={() => void handleConfirmOutbound("models", id)}
                    >
                      {t("settings.backup.confirm_outbound_btn")}
                    </button>
                  {/if}
                </li>
              {/each}
            </ul>
          {/if}
        </div>

        <div>
          <strong>{t("settings.backup.paused_webhooks")}</strong>
          {#if restoreStatus.paused_outbound.webhooks.length === 0}
            <span class="nk-muted"> · {t("settings.backup.paused_empty")}</span>
          {:else}
            <ul class="nk-list" data-testid="paused-webhooks-list" style="margin-top: 0.3rem;">
              {#each restoreStatus.paused_outbound.webhooks as w (outboundId(w))}
                {@const id = outboundId(w)}
                <li class="nk-list-item" data-outbound-confirmed={w.confirmed ? "true" : "false"}>
                  <span>{outboundLabel(w)} <code class="nk-muted">{id}</code></span>
                  {#if w.confirmed}
                    <span class="nk-muted">{t("settings.backup.badge_confirmed")}</span>
                  {:else}
                    <button
                      type="button"
                      class="nk-button"
                      disabled={busy}
                      data-testid={`confirm-outbound-webhooks-${id}`}
                      onclick={() => void handleConfirmOutbound("webhooks", id)}
                    >
                      {t("settings.backup.confirm_outbound_btn")}
                    </button>
                  {/if}
                </li>
              {/each}
            </ul>
          {/if}
        </div>

        <div>
          <strong>{t("settings.backup.paused_automations")}</strong>
          {#if restoreStatus.paused_outbound.automations.length === 0}
            <span class="nk-muted"> · {t("settings.backup.paused_empty")}</span>
          {:else}
            <ul class="nk-list" data-testid="paused-automations-list" style="margin-top: 0.3rem;">
              {#each restoreStatus.paused_outbound.automations as a (outboundId(a))}
                {@const id = outboundId(a)}
                <li class="nk-list-item" data-outbound-confirmed={a.confirmed ? "true" : "false"}>
                  <span>{outboundLabel(a)} <code class="nk-muted">{id}</code></span>
                  {#if a.confirmed}
                    <span class="nk-muted">{t("settings.backup.badge_confirmed")}</span>
                  {:else}
                    <button
                      type="button"
                      class="nk-button"
                      disabled={busy}
                      data-testid={`confirm-outbound-automations-${id}`}
                      onclick={() => void handleConfirmOutbound("automations", id)}
                    >
                      {t("settings.backup.confirm_outbound_btn")}
                    </button>
                  {/if}
                </li>
              {/each}
            </ul>
          {/if}
        </div>
      </div>

      {#if restoreStatus.quarantine_active}
        <button
          type="button"
          class="nk-button nk-button-primary"
          disabled={busy}
          data-testid="exit-quarantine-btn"
          onclick={() => void handleExitQuarantine()}
        >
          {t("settings.backup.exit_quarantine_btn")}
        </button>
      {/if}
    </section>
  {/if}

  <!-- Backup Chain Health Summary -->
  {#if chainStatus}
    <section class="nk-card" style="margin-bottom: 1rem;" data-testid="backup-chain-health">
      <div class="nk-row" style="justify-content: space-between; flex-wrap: wrap; gap: 0.5rem;">
        <h3 style="margin: 0;">{t("settings.backup.health_title")}</h3>
        <span
          style={chainStatus.healthy
            ? "display: inline-block; padding: 0.15rem 0.6rem; border-radius: 999px; font-size: 0.82rem; font-weight: 600; background: var(--nk-success-bg); color: var(--nk-success); border: 1px solid #bbf7d0;"
            : "display: inline-block; padding: 0.15rem 0.6rem; border-radius: 999px; font-size: 0.82rem; font-weight: 600; background: var(--nk-warning-bg); color: var(--nk-warning); border: 1px solid var(--nk-warning);"}
        >
          {chainStatus.healthy ? t("settings.backup.health_ok") : t("settings.backup.health_warn")}
        </span>
      </div>
      <div class="nk-muted" style="font-size: 0.88rem; margin-top: 0.5rem;">
        {t("settings.backup.published_count")}: {chainStatus.published_count} ·
        {t("settings.backup.failed_count")}: {chainStatus.failed_count} ·
        {t("settings.backup.key_version")}: v{chainStatus.active_key_version} ·
        {t("settings.backup.retention_days")}: {chainStatus.retention_days}
      </div>
      <div class="nk-muted" style="font-size: 0.88rem; margin-top: 0.25rem;">
        {t("settings.backup.latest_published")}:
        <code>{chainStatus.latest_published_id ?? t("settings.backup.none")}</code> ·
        {t("settings.backup.replication_target")}:
        <code>{chainStatus.replication_target_dir || t("settings.backup.none")}</code>
      </div>
    </section>
  {/if}

  <!-- Verification / Offline Export / Isolated Drill Reports -->
  {#if verifyReport}
    <div
      class={verifyReport.ok ? "nk-alert-success" : "nk-alert-error"}
      role="status"
      data-testid="backup-verify-result"
      data-verify-ok={verifyReport.ok ? "true" : "false"}
      style="margin-bottom: 1rem;"
    >
      <strong>{verifyReport.ok ? t("settings.backup.verify_ok") : t("settings.backup.verify_fail")}</strong>
      <div>
        <code>{verifyReport.backup_id}</code> · {t("settings.backup.verify_blocks")}: {verifyReport.verified_blocks} ·
        {t("settings.backup.verify_blobs")}: {verifyReport.verified_blobs}
      </div>
    </div>
  {/if}

  {#if offlineExportResult}
    <div class="nk-alert-success" role="status" data-testid="backup-offline-result" style="margin-bottom: 1rem;">
      <strong>{t("settings.backup.offline_done")}</strong>
      <div style="word-break: break-all;">
        {t("settings.backup.offline_path")}: <code>{offlineExportResult.archive_path}</code>
      </div>
      <div style="word-break: break-all;">
        {t("settings.backup.offline_sha256")}: <code>{offlineExportResult.archive_sha256.slice(0, 24)}</code>
        {#if offlineExportResult.manifest?.key_material_embedded === false}
          · {t("settings.backup.offline_no_keys")}
        {/if}
      </div>
    </div>
  {/if}

  {#if drillReport}
    <section
      class={drillReport.ok ? "nk-alert-success" : "nk-alert-error"}
      role="status"
      data-testid="restore-drill-result"
      data-drill-ok={drillReport.ok ? "true" : "false"}
      style="margin-bottom: 1rem;"
    >
      <strong>{t("settings.backup.drill_title")}: {drillReport.ok ? t("settings.backup.drill_ok") : t("settings.backup.drill_fail")}</strong>
      <div style="margin-top: 0.35rem;">
        <code>{drillReport.backup_id}</code> ·
        {t("settings.backup.drill_members")}: {drillReport.members_checked} ·
        {t("settings.backup.drill_permissions")}: {drillReport.permissions_checked} ·
        {t("settings.backup.drill_records")}: {drillReport.records_checked} ·
        {t("settings.backup.drill_references")}: {drillReport.references_checked} ·
        {t("settings.backup.drill_attachments")}: {drillReport.attachments_checked} ·
        {t("settings.backup.drill_formulas")}: {drillReport.formulas_checked}
      </div>
      {#if drillReport.missing_objects.length > 0}
        <div>{t("settings.backup.drill_missing")}: {drillReport.missing_objects.join(", ")}</div>
      {/if}
    </section>
  {/if}

  <!-- High-Risk Full-Site Restore Confirmation Dialog -->
  {#if restoreTargetBackupId}
    <section
      class="nk-card"
      style="border: 2px solid var(--nk-danger); margin-bottom: 1rem;"
      data-testid="restore-confirm-panel"
    >
      <h3 style="margin-top: 0; color: var(--nk-danger);">{t("settings.backup.restore_confirm_title")}</h3>
      <p style="margin-top: 0;">{t("settings.backup.restore_confirm_warning")}</p>
      <p class="nk-muted">
        {t("settings.backup.restore_target_label")}: <code>{restoreTargetBackupId}</code>
      </p>
      <form onsubmit={(e) => void handleExecuteRestore(e)} style="max-width: 28rem;">
        <div class="nk-field">
          <label for="nk-restore-phrase">{t("settings.backup.restore_phrase_label")}</label>
          <input
            id="nk-restore-phrase"
            class="nk-input"
            type="text"
            required
            data-testid="restore-confirm-phrase-input"
            bind:value={restoreConfirmPhrase}
          />
        </div>
        <div class="nk-row" style="gap: 0.5rem;">
          <button
            type="submit"
            class="nk-button nk-button-danger"
            disabled={busy || !restoreConfirmPhrase.trim()}
            data-testid="restore-execute-confirm-btn"
          >
            {t("settings.backup.restore_execute_btn")}
          </button>
          <button
            type="button"
            class="nk-button"
            disabled={busy}
            data-testid="restore-execute-cancel-btn"
            onclick={() => (restoreTargetBackupId = null)}
          >
            {t("settings.backup.restore_cancel_btn")}
          </button>
        </div>
      </form>
    </section>
  {/if}

  <!-- Recovery Points List -->
  <section class="nk-card" style="margin-bottom: 1rem;">
    <h3 style="margin-top: 0;">{t("settings.backup.points_title")}</h3>
    {#if points.length === 0}
      <p class="nk-muted" data-testid="backup-points-empty">{t("settings.backup.points_empty")}</p>
    {:else}
      <ul class="nk-list" data-testid="backup-points-list">
        {#each points as pt (pt.backup_id)}
          <li
            class="nk-list-item"
            style="flex-direction: column; align-items: stretch; gap: 0.45rem;"
            data-testid={`backup-row-${pt.backup_id}`}
          >
            <div class="nk-row" style="justify-content: space-between; flex-wrap: wrap; gap: 0.4rem;">
              <div>
                <strong><code>{pt.backup_id}</code></strong>
                <span class="nk-muted">
                  · {pt.kind === "full" ? t("settings.backup.kind_full") : t("settings.backup.kind_incremental")}
                  · {formatTs(pt.started_at_ms)}
                </span>
              </div>
              <span
                style={pt.status === "published"
                  ? "display: inline-block; padding: 0.1rem 0.5rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: var(--nk-success-bg); color: var(--nk-success); border: 1px solid #bbf7d0;"
                  : "display: inline-block; padding: 0.1rem 0.5rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: var(--nk-danger-bg); color: var(--nk-danger); border: 1px solid #fecaca;"}
              >
                {pt.status === "published"
                  ? t("settings.backup.status_published")
                  : t("settings.backup.status_failed")}
              </span>
            </div>
            <div class="nk-muted" style="font-size: 0.85rem;">
              {t("settings.backup.baseline_label")}: <code>{pt.baseline_id}</code> ·
              {t("settings.backup.objects_label")}: {pt.object_count} ·
              {t("settings.backup.changed_blocks_label")}: {pt.changed_block_count} ·
              {t("settings.backup.tombstones_label")}: {pt.tombstone_count} ·
              {t("settings.backup.auth_gen_label")}: {pt.auth_generation} ·
              {pt.replication_verified
                ? t("settings.backup.repl_verified_yes")
                : t("settings.backup.repl_verified_no")}
            </div>
            {#if pt.status === "published"}
              <div class="nk-row" style="flex-wrap: wrap; gap: 0.4rem;">
                <button
                  type="button"
                  class="nk-button"
                  disabled={busy}
                  data-testid={`backup-verify-${pt.backup_id}`}
                  onclick={() => void handleVerify(pt.backup_id)}
                >
                  {t("settings.backup.verify_btn")}
                </button>
                <button
                  type="button"
                  class="nk-button"
                  disabled={busy}
                  data-testid={`backup-offline-${pt.backup_id}`}
                  onclick={() => void handleOfflineExport(pt.backup_id)}
                >
                  {t("settings.backup.offline_export_btn")}
                </button>
                <button
                  type="button"
                  class="nk-button"
                  disabled={busy}
                  data-testid={`backup-drill-${pt.backup_id}`}
                  onclick={() => void handleRestoreDrill(pt.backup_id)}
                >
                  {t("settings.backup.drill_btn")}
                </button>
                <button
                  type="button"
                  class="nk-button nk-button-danger"
                  disabled={busy}
                  data-testid={`backup-restore-open-${pt.backup_id}`}
                  onclick={() => {
                    restoreTargetBackupId = pt.backup_id;
                    restoreConfirmPhrase = "RESTORE";
                  }}
                >
                  {t("settings.backup.restore_open_btn")}
                </button>
              </div>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  </section>

  <!-- Backup Policy & Directories Configuration -->
  <section class="nk-card" style="margin-bottom: 1rem;">
    <h3 style="margin-top: 0;">{t("settings.backup.config_title")}</h3>
    <form onsubmit={(e) => void handleSaveConfig(e)} style="max-width: 34rem;" data-testid="backup-config-form">
      <div class="nk-field">
        <label for="nk-bk-dir">{t("settings.backup.cfg_backup_dir")}</label>
        <input id="nk-bk-dir" class="nk-input" type="text" bind:value={cfgBackupDir} />
      </div>
      <div class="nk-field">
        <label for="nk-bk-repl">{t("settings.backup.cfg_replication_dir")}</label>
        <input id="nk-bk-repl" class="nk-input" type="text" bind:value={cfgReplicationDir} />
      </div>
      <div class="nk-field">
        <label for="nk-bk-off">{t("settings.backup.cfg_offline_dir")}</label>
        <input id="nk-bk-off" class="nk-input" type="text" bind:value={cfgOfflineDir} />
      </div>
      <div class="nk-row" style="flex-wrap: wrap; gap: 0.75rem;">
        <div class="nk-field" style="flex: 1; min-width: 9rem;">
          <label for="nk-bk-ret">{t("settings.backup.cfg_retention_days")}</label>
          <input
            id="nk-bk-ret"
            class="nk-input"
            type="number"
            min="1"
            max="3650"
            data-testid="backup-cfg-retention"
            bind:value={cfgRetentionDays}
          />
        </div>
        <div class="nk-field" style="flex: 1; min-width: 9rem;">
          <label for="nk-bk-fh">{t("settings.backup.cfg_full_hours")}</label>
          <input id="nk-bk-fh" class="nk-input" type="number" min="1" max="720" bind:value={cfgFullHours} />
        </div>
        <div class="nk-field" style="flex: 1; min-width: 9rem;">
          <label for="nk-bk-im">{t("settings.backup.cfg_inc_mins")}</label>
          <input id="nk-bk-im" class="nk-input" type="number" min="5" max="1440" bind:value={cfgIncMins} />
        </div>
      </div>
      <div class="nk-field">
        <label class="nk-row" style="gap: 0.45rem;">
          <input type="checkbox" bind:checked={cfgRequireRepl} />
          <span>{t("settings.backup.cfg_require_repl")}</span>
        </label>
      </div>
      <button
        type="submit"
        class="nk-button nk-button-primary"
        disabled={busy}
        data-testid="backup-cfg-save-btn"
      >
        {t("settings.backup.cfg_save_btn")}
      </button>
    </form>
  </section>

  <!-- Site Restore History -->
  {#if restoreStatus}
    <section class="nk-card">
      <h3 style="margin-top: 0;">{t("settings.backup.history_title")}</h3>
      {#if restoreStatus.history.length === 0}
        <p class="nk-muted">{t("settings.backup.history_empty")}</p>
      {:else}
        <ul class="nk-list" data-testid="restore-history-list">
          {#each restoreStatus.history as h (h.restore_id)}
            <li class="nk-list-item">
              <div>
                <strong><code>{h.restore_id}</code></strong>
                <span class="nk-muted">
                  · <code>{h.backup_id}</code>
                  {#if h.pre_restore_backup_id}
                    · {t("settings.backup.restore_pre_backup")}: <code>{h.pre_restore_backup_id}</code>
                  {/if}
                </span>
              </div>
              <span class="nk-muted">{formatTs(h.started_at_ms)}</span>
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {/if}
</div>

<script lang="ts">
  import { onMount, type Component } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";
  import type { Locale } from "../i18n/index";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface TowerConnectionSummary {
    connection_uid: string;
    label?: string;
    base_url?: string;
    status?: string;
    token_fingerprint?: string;
  }

  let {
    t,
    locale = "zh-CN",
  }: {
    t: Translator;
    locale?: Locale;
  } = $props();

  let subTab = $state<"tower" | "export" | "recycle">("tower");
  let ExportImportComp = $state<Component<any> | null>(null);
  let RecycleBinComp = $state<Component<any> | null>(null);

  let scopePreview = $state<Record<string, unknown> | null>(null);
  let connections = $state<TowerConnectionSummary[]>([]);
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      const apiErr = err as ApiError;
      const translated = t(apiErr.message_id);
      if (translated && translated !== apiErr.message_id) return translated;
      if (apiErr.message) return apiErr.message;
    }
    return t("system.error.internal");
  }

  async function selectSubTab(next: "tower" | "export" | "recycle"): Promise<void> {
    subTab = next;
    if (next === "export" && !ExportImportComp) {
      try {
        const mod = await import("./ProjectExportImportPanel.svelte");
        ExportImportComp = mod.default;
      } catch {
        // Ignore aborted chunk preloads during route navigation.
      }
    } else if (next === "recycle" && !RecycleBinComp) {
      try {
        const mod = await import("./RecycleBinPanel.svelte");
        RecycleBinComp = mod.default;
      } catch {
        // Ignore aborted chunk preloads during route navigation.
      }
    }
  }

  async function loadMigrationStatus(): Promise<void> {
    busy = true;
    errorMsg = null;
    try {
      const [scopeRes, connRes] = await Promise.all([
        apiRequest<Record<string, unknown>>("/api/v1/migrations/tower/scope-preview").catch(
          () => null,
        ),
        apiRequest<{ connections: TowerConnectionSummary[] }>(
          "/api/v1/migrations/tower/connections",
        ).catch(() => ({ connections: [] as TowerConnectionSummary[] })),
      ]);
      scopePreview = scopeRes;
      connections = connRes.connections ?? [];
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    void loadMigrationStatus();
  });
</script>

<div data-testid="migration-settings-panel">
  <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.75rem;">
    <div>
      <h2 style="margin: 0 0 0.25rem 0;">{t("settings.migration.title")}</h2>
      <p class="nk-muted" style="margin: 0;">{t("settings.migration.subtitle")}</p>
    </div>
    {#if subTab === "tower"}
      <button
        type="button"
        class="nk-button"
        disabled={busy}
        data-testid="migration-refresh-btn"
        onclick={() => void loadMigrationStatus()}
      >
        {t("settings.migration.refresh_btn")}
      </button>
    {/if}
  </div>

  <div class="nk-row" role="group" aria-label={t("settings.migration.title")} style="margin-bottom: 1rem;">
    <button
      type="button"
      class="nk-button"
      aria-pressed={subTab === "tower"}
      data-testid="migration-subtab-tower"
      onclick={() => void selectSubTab("tower")}
    >
      {t("settings.migration.subtab_tower")}
    </button>
    <button
      type="button"
      class="nk-button"
      aria-pressed={subTab === "export"}
      data-testid="migration-subtab-export"
      onclick={() => void selectSubTab("export")}
    >
      {t("settings.migration.subtab_export")}
    </button>
    <button
      type="button"
      class="nk-button"
      aria-pressed={subTab === "recycle"}
      data-testid="migration-subtab-recycle"
      onclick={() => void selectSubTab("recycle")}
    >
      {t("settings.migration.subtab_recycle")}
    </button>
  </div>

  {#if subTab === "tower"}
    {#if errorMsg}
      <div class="nk-alert-error" role="alert">{errorMsg}</div>
    {/if}

    <div class="nk-alert-success" role="status" data-testid="migration-backup-notice">
      {t("settings.migration.backup_notice")}
    </div>

    <section class="nk-card">
      <h3 style="margin-top: 0;">{t("settings.migration.scope_title")}</h3>
      {#if scopePreview}
        <pre
          class="nk-mono"
          style="margin: 0; white-space: pre-wrap; overflow-wrap: anywhere;"
          data-testid="migration-scope-preview"
        >{JSON.stringify(scopePreview, null, 2)}</pre>
      {:else}
        <p class="nk-muted">{t("ui.state.loading")}</p>
      {/if}
    </section>

    <section class="nk-card">
      <h3 style="margin-top: 0;">{t("settings.migration.connections_title")}</h3>
      {#if connections.length === 0}
        <p class="nk-muted" data-testid="migration-connections-empty">
          {t("settings.migration.connections_empty")}
        </p>
      {:else}
        <ul class="nk-list" data-testid="migration-connections-list">
          {#each connections as conn (conn.connection_uid)}
            <li class="nk-list-item">
              <div>
                <strong>{conn.label || conn.connection_uid}</strong>
                {#if conn.base_url}
                  <span class="nk-muted"> · {conn.base_url}</span>
                {/if}
                {#if conn.status}
                  <span class="nk-muted"> · {conn.status}</span>
                {/if}
              </div>
              {#if conn.token_fingerprint}
                <code>{conn.token_fingerprint}</code>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {:else if subTab === "export"}
    {#if ExportImportComp}
      <ExportImportComp {t} {locale} />
    {:else}
      <p class="nk-muted">{t("ui.state.loading")}</p>
    {/if}
  {:else if subTab === "recycle"}
    {#if RecycleBinComp}
      <RecycleBinComp {t} {locale} />
    {:else}
      <p class="nk-muted">{t("ui.state.loading")}</p>
    {/if}
  {/if}
</div>

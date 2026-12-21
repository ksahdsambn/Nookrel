<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";
  import type { Locale } from "../i18n/index";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface RecycleBinItem {
    resource_type: string;
    resource_uid: string;
    project_uid: string | null;
    title: string;
    original_location: string;
    deleted_by_uid: string | null;
    deleted_at_ms: number;
    expires_at_ms: number;
    expired: boolean;
    references_count: number;
    references_summary: string;
    recoverable_scope: string;
  }

  const RESOURCE_TYPES = ["all", "project", "task", "document", "table", "workbook", "file"] as const;

  let {
    t,
    locale = "zh-CN",
  }: {
    t: Translator;
    locale?: Locale;
  } = $props();

  let items = $state<RecycleBinItem[]>([]);
  let filterType = $state<string>("all");
  let purgeDrafts = $state<Record<string, string>>({});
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

  function typeLabel(rt: string): string {
    const key = `settings.recycle.type_${rt}`;
    const v = t(key);
    return v === key ? rt : v;
  }

  async function loadRecycleBin(): Promise<void> {
    errorMsg = null;
    try {
      const qs =
        filterType !== "all" ? `?resource_type=${encodeURIComponent(filterType)}` : "";
      const res = await apiRequest<{ items: RecycleBinItem[] }>(`/api/v1/recycle-bin${qs}`);
      items = res.items ?? [];
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function handleRestore(item: RecycleBinItem): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(
        `/api/v1/recycle-bin/${encodeURIComponent(item.resource_type)}/${encodeURIComponent(item.resource_uid)}/restore`,
        { method: "POST", csrf: true, body: {} },
      );
      infoMsg = t("settings.recycle.restored_ok");
      await loadRecycleBin();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handlePurge(item: RecycleBinItem): Promise<void> {
    const confirmText = (purgeDrafts[item.resource_uid] ?? "").trim();
    if (!confirmText) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(
        `/api/v1/recycle-bin/${encodeURIComponent(item.resource_type)}/${encodeURIComponent(item.resource_uid)}/purge`,
        { method: "POST", csrf: true, body: { confirm_text: confirmText } },
      );
      purgeDrafts = { ...purgeDrafts, [item.resource_uid]: "" };
      infoMsg = t("settings.recycle.purged_ok");
      await loadRecycleBin();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    void loadRecycleBin();
  });
</script>

<section class="nk-card" data-testid="recycle-bin-panel">
  <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.75rem;">
    <h3 style="margin: 0;">{t("settings.recycle.title")}</h3>
    <button
      type="button"
      class="nk-button"
      disabled={busy}
      data-testid="recycle-refresh-btn"
      onclick={() => void loadRecycleBin()}
    >
      {t("settings.recycle.refresh_btn")}
    </button>
  </div>

  <p class="nk-muted" style="margin-top: 0;" data-testid="recycle-retention-notice">
    {t("settings.recycle.retention_notice")}
  </p>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="recycle-error">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="recycle-info">{infoMsg}</div>
  {/if}

  <div class="nk-field" style="max-width: 18rem;">
    <label for="nk-recycle-filter">{t("settings.recycle.filter_label")}</label>
    <select
      id="nk-recycle-filter"
      class="nk-input"
      data-testid="recycle-type-filter"
      bind:value={filterType}
      onchange={() => void loadRecycleBin()}
    >
      {#each RESOURCE_TYPES as rt (rt)}
        <option value={rt}>{typeLabel(rt)}</option>
      {/each}
    </select>
  </div>

  {#if items.length === 0}
    <p class="nk-muted" data-testid="recycle-empty">{t("settings.recycle.empty")}</p>
  {:else}
    <ul class="nk-list" data-testid="recycle-list">
      {#each items as item (`${item.resource_type}:${item.resource_uid}`)}
        <li
          class="nk-list-item"
          style="flex-direction: column; align-items: stretch; gap: 0.45rem;"
          data-testid={`recycle-row-${item.resource_type}-${item.resource_uid}`}
        >
          <div class="nk-row" style="justify-content: space-between;">
            <div>
              <strong>{item.title}</strong>
              <span class="nk-muted">
                · {typeLabel(item.resource_type)} · <code>{item.resource_uid}</code>
              </span>
            </div>
            {#if item.expired}
              <span
                style="display: inline-block; padding: 0.1rem 0.5rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: var(--nk-danger-bg); color: var(--nk-danger); border: 1px solid #fecaca;"
              >
                {t("settings.recycle.expired_badge")}
              </span>
            {/if}
          </div>

          <div class="nk-muted" style="font-size: 0.88rem;">
            <div>
              {t("settings.recycle.location_label")}: {item.original_location} ·
              {t("settings.recycle.expires_label")}: {formatTs(item.expires_at_ms)}
            </div>
            {#if item.references_summary}
              <div>{t("settings.recycle.refs_label")}: {item.references_summary}</div>
            {/if}
            {#if item.recoverable_scope}
              <div>{t("settings.recycle.scope_label")}: {item.recoverable_scope}</div>
            {/if}
          </div>

          <div class="nk-row" style="gap: 0.45rem; flex-wrap: wrap;">
            <button
              type="button"
              class="nk-button nk-button-primary"
              disabled={busy || item.expired}
              data-testid={`recycle-restore-${item.resource_uid}`}
              onclick={() => void handleRestore(item)}
            >
              {t("settings.recycle.restore_btn")}
            </button>
            <label class="nk-sr-only" for={`purge-${item.resource_uid}`}>
              {t("settings.recycle.purge_confirm_label")}
            </label>
            <input
              id={`purge-${item.resource_uid}`}
              class="nk-input"
              style="width: 14rem;"
              type="text"
              placeholder={t("settings.recycle.purge_confirm_label")}
              data-testid={`recycle-purge-input-${item.resource_uid}`}
              bind:value={purgeDrafts[item.resource_uid]}
            />
            <button
              type="button"
              class="nk-button nk-button-danger"
              disabled={busy || !(purgeDrafts[item.resource_uid] ?? "").trim()}
              data-testid={`recycle-purge-btn-${item.resource_uid}`}
              onclick={() => void handlePurge(item)}
            >
              {t("settings.recycle.purge_btn")}
            </button>
          </div>
        </li>
      {/each}
    </ul>
  {/if}
</section>

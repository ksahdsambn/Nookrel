<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest } from "../api/client";
  import {
    formatBlueprintError,
    formatSampleValues,
    type SampleRecordItem,
  } from "./tableBlueprintHelpers";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  let {
    t,
    tableUid,
    canWrite = false,
    onClose,
    onPromoted,
  }: {
    t: Translator;
    tableUid: string;
    canWrite?: boolean;
    onClose: () => void;
    onPromoted: () => void;
  } = $props();

  let samples = $state<SampleRecordItem[]>([]);
  let loading = $state(true);
  let busyUid = $state<string | null>(null);
  let errMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);
  let lastLoadedTableUid = $state<string | null>(null);

  async function loadSamples(targetTableUid: string): Promise<void> {
    if (!targetTableUid) return;
    loading = true;
    errMsg = null;
    try {
      const res = await apiRequest<{
        items?: SampleRecordItem[];
        sample_records?: SampleRecordItem[];
      }>(`/api/v1/tables/${encodeURIComponent(targetTableUid)}/sample-records`);
      samples = res.items ?? res.sample_records ?? [];
    } catch (e) {
      errMsg = formatBlueprintError(t, e);
    } finally {
      loading = false;
    }
  }

  async function handlePromote(sampleUid: string): Promise<void> {
    if (!canWrite || busyUid) return;
    busyUid = sampleUid;
    errMsg = null;
    infoMsg = null;
    try {
      await apiRequest(
        `/api/v1/tables/${encodeURIComponent(tableUid)}/sample-records/${encodeURIComponent(sampleUid)}/promote`,
        { method: "POST", csrf: true, body: {} },
      );
      infoMsg = t("ai.samples.promoted_notice");
      await loadSamples(tableUid);
      onPromoted();
    } catch (e) {
      errMsg = formatBlueprintError(t, e);
    } finally {
      busyUid = null;
    }
  }

  async function handleDelete(sampleUid: string): Promise<void> {
    if (!canWrite || busyUid) return;
    busyUid = sampleUid;
    errMsg = null;
    infoMsg = null;
    try {
      await apiRequest(
        `/api/v1/tables/${encodeURIComponent(tableUid)}/sample-records/${encodeURIComponent(sampleUid)}`,
        { method: "DELETE", csrf: true },
      );
      infoMsg = t("ai.samples.deleted_notice");
      await loadSamples(tableUid);
    } catch (e) {
      errMsg = formatBlueprintError(t, e);
    } finally {
      busyUid = null;
    }
  }

  async function handleClearAll(): Promise<void> {
    if (!canWrite || busyUid) return;
    busyUid = "__all__";
    errMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/tables/${encodeURIComponent(tableUid)}/sample-records`, {
        method: "DELETE",
        csrf: true,
      });
      infoMsg = t("ai.samples.deleted_notice");
      await loadSamples(tableUid);
    } catch (e) {
      errMsg = formatBlueprintError(t, e);
    } finally {
      busyUid = null;
    }
  }

  $effect(() => {
    if (tableUid && tableUid !== lastLoadedTableUid) {
      lastLoadedTableUid = tableUid;
      void loadSamples(tableUid);
    }
  });

  onMount(() => {
    if (tableUid) {
      lastLoadedTableUid = tableUid;
      void loadSamples(tableUid);
    }
  });
</script>

<section
  class="nk-samples-drawer"
  aria-label={t("ai.samples.title")}
  data-testid="table-sample-records-drawer"
>
  <div class="nk-row" style="justify-content: space-between;">
    <h3 style="margin: 0; font-size: 1rem;">
      {t("ai.samples.title")} (<span data-testid="table-samples-count">{samples.length}</span>)
    </h3>
    <div class="nk-row">
      {#if canWrite && samples.length > 0}
        <button
          type="button"
          class="nk-button nk-button-danger"
          disabled={busyUid !== null}
          data-testid="table-samples-clear-btn"
          onclick={() => void handleClearAll()}
        >
          {t("ai.samples.clear_all_btn")}
        </button>
      {/if}
      <button
        type="button"
        class="nk-button"
        data-testid="table-samples-close-btn"
        onclick={onClose}
      >
        {t("ai.samples.close")}
      </button>
    </div>
  </div>

  <p class="nk-muted" style="margin: 0; font-size: 0.85rem;" data-testid="table-samples-isolation-note">
    {t("ai.samples.isolation_note")}
  </p>

  {#if errMsg}
    <p class="nk-alert-error" role="alert" data-testid="table-samples-error">{errMsg}</p>
  {/if}
  {#if infoMsg}
    <p class="nk-alert-success" role="status" data-testid="table-samples-notice">{infoMsg}</p>
  {/if}

  {#if loading}
    <p class="nk-muted">{t("system.status.loading")}</p>
  {:else if samples.length === 0}
    <p class="nk-muted" data-testid="table-samples-empty">{t("ai.samples.empty")}</p>
  {:else}
    <ul class="nk-list" data-testid="table-samples-list">
      {#each samples as item (item.sample_uid)}
        <li class="nk-list-item" data-testid={`sample-row-${item.sample_uid}`}>
          <div style="flex: 1 1 14rem;">
            <span class="nk-sample-badge">{t("ai.samples.badge")}</span>
            <span>{formatSampleValues(item.values)}</span>
          </div>
          {#if canWrite}
            <div class="nk-row">
              <button
                type="button"
                class="nk-button nk-button-primary"
                disabled={busyUid !== null}
                data-testid={`sample-promote-${item.sample_uid}`}
                onclick={() => void handlePromote(item.sample_uid)}
              >
                {t("ai.samples.promote_btn")}
              </button>
              <button
                type="button"
                class="nk-button nk-button-danger"
                disabled={busyUid !== null}
                data-testid={`sample-delete-${item.sample_uid}`}
                onclick={() => void handleDelete(item.sample_uid)}
              >
                {t("ai.samples.delete_btn")}
              </button>
            </div>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .nk-samples-drawer {
    margin: 0.75rem 0;
    padding: 0.75rem;
    border: 1px solid #f59e0b;
    border-radius: 6px;
    background: #fffbeb;
    color: var(--nk-text, #0f172a);
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
  }

  .nk-sample-badge {
    display: inline-block;
    padding: 0.1rem 0.45rem;
    border-radius: 999px;
    background: #fef3c7;
    color: #92400e;
    border: 1px solid #f59e0b;
    font-size: 0.76rem;
    font-weight: 700;
    margin-right: 0.4rem;
  }
</style>

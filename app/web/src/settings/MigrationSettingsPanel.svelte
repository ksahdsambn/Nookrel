<script lang="ts">
  import { onMount } from "svelte";
  import type { Translator } from "../contracts/types";
  import type { Locale } from "../i18n/index";
  import Icon from "../ui/Icon.svelte";

  type ExportImportComponent = typeof import("./ProjectExportImportPanel.svelte").default;
  type RecycleBinComponent = typeof import("./RecycleBinPanel.svelte").default;

  let {
    t,
    locale = "zh-CN",
  }: {
    t: Translator;
    locale?: Locale;
  } = $props();

  let subTab = $state<"export" | "recycle">("export");
  let ExportImportComp = $state<ExportImportComponent | null>(null);
  let RecycleBinComp = $state<RecycleBinComponent | null>(null);

  async function selectSubTab(next: "export" | "recycle"): Promise<void> {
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

  onMount(() => {
    void selectSubTab("export");
  });
</script>

<div class="nk-migration-panel" data-testid="migration-settings-panel">
  <div class="nk-migration-head">
    <h2 class="nk-migration-title">{t("settings.migration.title")}</h2>
    <p class="nk-muted nk-migration-subtitle">{t("settings.migration.subtitle")}</p>
  </div>

  <div
    class="nk-pill-tabs nk-migration-tabs"
    role="group"
    aria-label={t("settings.migration.title")}
  >
    <button
      type="button"
      class={`nk-pill-tab ${subTab === "export" ? "is-active" : ""}`}
      aria-pressed={subTab === "export"}
      data-testid="migration-subtab-export"
      onclick={() => void selectSubTab("export")}
    >
      <Icon name="archive" size={14} />
      <span>{t("settings.migration.subtab_export")}</span>
    </button>
    <button
      type="button"
      class={`nk-pill-tab ${subTab === "recycle" ? "is-active" : ""}`}
      aria-pressed={subTab === "recycle"}
      data-testid="migration-subtab-recycle"
      onclick={() => void selectSubTab("recycle")}
    >
      <Icon name="refresh" size={14} />
      <span>{t("settings.migration.subtab_recycle")}</span>
    </button>
  </div>

  {#if subTab === "export"}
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

<style>
  .nk-migration-panel {
    display: flex;
    flex-direction: column;
    gap: 1rem;
    min-width: 0;
  }

  .nk-migration-head {
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
  }

  .nk-migration-title {
    margin: 0 !important;
  }

  .nk-migration-subtitle {
    margin: 0;
    font-size: 0.86rem;
    max-width: 44rem;
  }

  .nk-migration-tabs {
    align-self: flex-start;
    max-width: 100%;
    padding: 0.24rem;
    border-radius: var(--nk-radius-pill);
    background: var(--nk-surface-subtle);
    border: 1px solid var(--nk-hairline);
  }
</style>

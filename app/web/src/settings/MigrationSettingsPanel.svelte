<script lang="ts">
  import { onMount, type Component } from "svelte";
  import type { Locale } from "../i18n/index";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  let {
    t,
    locale = "zh-CN",
  }: {
    t: Translator;
    locale?: Locale;
  } = $props();

  let subTab = $state<"export" | "recycle">("export");
  let ExportImportComp = $state<Component<any> | null>(null);
  let RecycleBinComp = $state<Component<any> | null>(null);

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

<div data-testid="migration-settings-panel">
  <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.75rem;">
    <div>
      <h2 style="margin: 0 0 0.25rem 0;">{t("settings.migration.title")}</h2>
      <p class="nk-muted" style="margin: 0;">{t("settings.migration.subtitle")}</p>
    </div>
  </div>

  <div class="nk-row" role="group" aria-label={t("settings.migration.title")} style="margin-bottom: 1rem;">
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

<script lang="ts">
  import { onMount } from "svelte";
  import DraftTestPage from "./drafts/DraftTestPage.svelte";
  import {
    DEFAULT_LOCALE,
    formatMessage,
    loadCatalog,
    resolveGuestLocale,
    saveGuestLocale,
    SUPPORTED_LOCALES,
    type Locale,
    type MessageCatalog,
  } from "./i18n/index";

  let locale = $state<Locale>(DEFAULT_LOCALE);
  let catalog = $state<MessageCatalog>({});
  let ready = $state(false);
  let isDraftTestRoute = $state(false);

  const t = $derived((id: string, params?: Record<string, string | number | Date>) =>
    formatMessage(locale, catalog, id, params),
  );

  async function selectLocale(next: Locale): Promise<void> {
    const loaded = await loadCatalog(next);
    locale = next;
    catalog = loaded;
    ready = true;
    document.documentElement.lang = next;
    saveGuestLocale(window.localStorage, next);
  }

  onMount(() => {
    const allowTestRoutes =
      import.meta.env.DEV || import.meta.env.VITE_ENABLE_TEST_ROUTES === "1";
    isDraftTestRoute = allowTestRoutes && window.location.pathname === "/__test/drafts";
    const initial = resolveGuestLocale(window.localStorage);
    void selectLocale(initial);
  });
</script>

<div class="nk-shell">
  <header class="nk-header">
    <strong>{ready ? t("app.shell.title") : "Nookrel"}</strong>
    <nav aria-label={ready ? t("app.shell.title") : "Nookrel"}>
      <ul class="nk-nav">
        <li>{ready ? t("app.nav.projects") : ""}</li>
        <li>{ready ? t("app.nav.progress") : ""}</li>
        <li>{ready ? t("app.nav.activity") : ""}</li>
        <li>{ready ? t("app.nav.mine") : ""}</li>
      </ul>
    </nav>
    <div role="group" aria-label={ready ? t("app.locale.label") : "Language"}>
      {#each SUPPORTED_LOCALES as loc (loc)}
        <button
          type="button"
          class="nk-button"
          aria-pressed={locale === loc}
          onclick={() => void selectLocale(loc)}
        >
          {loc === "zh-CN" ? "简体中文" : "English"}
        </button>
      {/each}
    </div>
  </header>
  <main>
    {#if ready}
      {#if isDraftTestRoute}
        <DraftTestPage {t} />
      {:else}
        <h1>{t("app.shell.title")}</h1>
        <p>{t("system.status.ready", { serviceName: "Nookrel" })}</p>
        <p>{t("common.items.count", { count: 4 })}</p>
      {/if}
    {/if}
  </main>
</div>

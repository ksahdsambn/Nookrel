<script lang="ts">
  import { onMount, type Component } from "svelte";
  import { apiRequest, setCsrfToken, type AuthStatus, type SessionUser } from "./api/client";
  import AuthFlow from "./auth/AuthFlow.svelte";
  import BrandMark from "./ui/BrandMark.svelte";
  import Icon from "./ui/Icon.svelte";
  import { liquidGlass } from "./ui/liquidGlass";
  import { getTheme, subscribeTheme, toggleTheme, type ThemeMode } from "./ui/theme";
  import {
    DEFAULT_LOCALE,
    formatMessage,
    loadAuthCatalog,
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
  let routePath = $state("/");
  let routeSearch = $state("");
  let isDraftTestRoute = $state(false);
  let status = $state<AuthStatus | null>(null);
  let DraftTestComp = $state<Component<any> | null>(null);
  let AppShellComp = $state<Component<any> | null>(null);
  let OAuthConsentComp = $state<Component<any> | null>(null);
  let theme = $state<ThemeMode>(getTheme());

  const isOAuthAuthorizeRoute = $derived(routePath === "/oauth/authorize");

  const t = $derived((id: string, params?: Record<string, string | number | Date>) =>
    formatMessage(locale, catalog, id, params),
  );

  const themeToggleLabel = $derived(
    theme === "dark"
      ? ready
        ? t("app.theme.toggle_to_light")
        : "Switch to light theme"
      : ready
        ? t("app.theme.toggle_to_dark")
        : "Switch to dark theme",
  );

  function normalizeLocaleTag(raw: string | null | undefined): Locale {
    if (raw && raw.toLowerCase().startsWith("en")) return "en";
    return "zh-CN";
  }

  async function applyLocale(
    next: Locale,
    persistGuest: boolean,
    persistAccount: boolean,
    fullCatalog = false,
  ): Promise<void> {
    const needFull =
      fullCatalog ||
      Boolean(status?.authenticated && status.user && !status.user.must_change_password) ||
      isDraftTestRoute;
    const loaded = needFull ? await loadCatalog(next) : await loadAuthCatalog(next);
    locale = next;
    catalog = loaded;
    ready = true;
    document.documentElement.lang = next;
    if (persistGuest) {
      saveGuestLocale(window.localStorage, next);
    }
    if (persistAccount && status?.authenticated) {
      try {
        await apiRequest("/api/v1/auth/locale", {
          method: "POST",
          csrf: true,
          body: { locale: next },
        });
        if (status.user) {
          status = { ...status, user: { ...status.user, locale: next } };
        }
      } catch {
        // Keep UI locale applied; server sync failure does not crash view.
      }
    }
  }

  async function handleLocaleClick(next: Locale): Promise<void> {
    const isAuth = Boolean(status?.authenticated);
    await applyLocale(next, !isAuth, isAuth);
  }

  function navigate(path: string, state: Record<string, unknown> = {}): void {
    const current = window.location.pathname + window.location.search;
    if (current !== path) {
      window.history.pushState(state, "", path);
    }
    const qIdx = path.indexOf("?");
    routePath = qIdx >= 0 ? path.slice(0, qIdx) : path;
    routeSearch = qIdx >= 0 ? path.slice(qIdx) : "";
  }

  async function ensureAppShell(): Promise<void> {
    if (!AppShellComp) {
      const mod = await import("./shell/AppShell.svelte");
      AppShellComp = mod.default;
    }
  }

  async function ensureOAuthConsent(): Promise<void> {
    if (!OAuthConsentComp) {
      const mod = await import("./oauth/OAuthConsentView.svelte");
      OAuthConsentComp = mod.default;
    }
  }

  $effect(() => {
    if (!ready || !status?.authenticated || !status.user || status.user.must_change_password) {
      return;
    }
    if (isOAuthAuthorizeRoute) {
      void ensureOAuthConsent();
    } else {
      void ensureAppShell();
    }
  });

  async function refreshAuthStatus(): Promise<void> {
    try {
      const s = await apiRequest<AuthStatus>("/api/v1/auth/status");
      status = s;
      setCsrfToken(s.csrf_token);
      if (s.authenticated && s.user) {
        const userLoc = normalizeLocaleTag(s.user.locale);
        await applyLocale(userLoc, false, false, !s.user.must_change_password);
        if (!s.user.must_change_password) {
          if (routePath === "/oauth/authorize") {
            await ensureOAuthConsent();
          } else {
            await ensureAppShell();
          }
        }
      } else {
        const guestLoc = resolveGuestLocale(window.localStorage);
        await applyLocale(guestLoc, false, false, false);
      }
    } catch {
      status = {
        initialized: true,
        mail_enabled: false,
        default_locale: DEFAULT_LOCALE,
        public_registration_enabled: false,
        authenticated: false,
        csrf_token: null,
        session_uid: null,
        user: null,
      };
      const guestLoc = resolveGuestLocale(window.localStorage);
      await applyLocale(guestLoc, false, false);
    }
  }

  async function handleAuthenticated(
    user: SessionUser,
    csrfToken: string,
    effectiveLocale: string,
  ): Promise<void> {
    setCsrfToken(csrfToken);
    status = {
      ...(status ?? {
        initialized: true,
        mail_enabled: false,
        default_locale: DEFAULT_LOCALE,
        public_registration_enabled: false,
        session_uid: null,
      }),
      authenticated: true,
      csrf_token: csrfToken,
      user,
    };
    const nextLoc = normalizeLocaleTag(effectiveLocale);
    await applyLocale(nextLoc, false, false, !user.must_change_password);
    if (!user.must_change_password) {
      if (routePath === "/oauth/authorize") {
        await ensureOAuthConsent();
      } else {
        await ensureAppShell();
        if (!routePath.startsWith("/projects/")) {
          navigate("/");
        }
      }
    }
  }

  function clearAccountScopedStorage(userUid: string | null | undefined): void {
    try {
      const encoded = userUid ? encodeURIComponent(userUid) : null;
      const toRemove: string[] = [];
      for (let i = 0; i < window.localStorage.length; i += 1) {
        const key = window.localStorage.key(i);
        if (!key) continue;
        if (
          key.startsWith("nookrel:draft:") ||
          key.startsWith("nookrel.projects.viewMode.") ||
          (encoded && key.includes(encoded))
        ) {
          toRemove.push(key);
        }
      }
      for (const key of toRemove) {
        window.localStorage.removeItem(key);
      }
    } catch {
      // Ignore storage cleanup errors on restricted browsers.
    }
    try {
      window.sessionStorage.clear();
    } catch {
      // Ignore sessionStorage cleanup errors.
    }
  }

  async function handleLogout(allDevices: boolean): Promise<void> {
    const prevUserUid = status?.user?.user_uid;
    try {
      await apiRequest(allDevices ? "/api/v1/auth/logout-all" : "/api/v1/auth/logout", {
        method: "POST",
        csrf: true,
      });
    } finally {
      clearAccountScopedStorage(prevUserUid);
      setCsrfToken(null);
      if (status) {
        status = { ...status, authenticated: false, csrf_token: null, session_uid: null, user: null };
      }
      const guestLoc = resolveGuestLocale(window.localStorage);
      await applyLocale(guestLoc, false, false);
      navigate("/login");
    }
  }

  onMount(() => {
    const unsubTheme = subscribeTheme((next) => {
      theme = next;
    });
    routePath = window.location.pathname;
    routeSearch = window.location.search;
    const onPop = () => {
      routePath = window.location.pathname;
      routeSearch = window.location.search;
    };
    window.addEventListener("popstate", onPop);

    const allowTestRoutes =
      import.meta.env.DEV || import.meta.env.VITE_ENABLE_TEST_ROUTES === "1";
    isDraftTestRoute = allowTestRoutes && routePath === "/__test/drafts";
    if (isDraftTestRoute) {
      void (async () => {
        const guestLoc = resolveGuestLocale(window.localStorage);
        await applyLocale(guestLoc, false, false, true);
        const mod = await import("./drafts/DraftTestPage.svelte");
        DraftTestComp = mod.default;
      })();
    } else {
      void refreshAuthStatus();
    }

    return () => {
      unsubTheme();
      window.removeEventListener("popstate", onPop);
    };
  });
</script>

{#if ready && status?.authenticated && status.user && !status.user.must_change_password && !isOAuthAuthorizeRoute && AppShellComp}
  <AppShellComp
    {t}
    {locale}
    {status}
    user={status.user}
    {routePath}
    onNavigate={navigate}
    onSelectLocale={handleLocaleClick}
    onLogout={handleLogout}
    onRefreshStatus={refreshAuthStatus}
  />
{:else}
  <div class="nk-shell nk-guest-shell">
    <div class="nk-guest-topbar-wrap">
      <header class="nk-header nk-guest-header liquid-glass" use:liquidGlass>
        <div class="nk-brand">
          <BrandMark size={28} />
          <strong class="nk-brand-name">{ready ? t("app.shell.title") : "Nookrel"}</strong>
        </div>
        <div class="nk-guest-controls">
          <div class="nk-locale-pills" role="group" aria-label={ready ? t("app.locale.label") : "Language"}>
            {#each SUPPORTED_LOCALES as loc (loc)}
              <button
                type="button"
                class={`nk-locale-pill ${locale === loc ? "is-active" : ""}`}
                data-testid={`locale-btn-${loc}`}
                aria-pressed={locale === loc}
                onclick={() => void handleLocaleClick(loc)}
              >
                {loc === "zh-CN" ? "简体中文" : "English"}
              </button>
            {/each}
          </div>
          <button
            type="button"
            class="nk-guest-icon-btn"
            data-testid="theme-toggle"
            aria-label={themeToggleLabel}
            title={themeToggleLabel}
            onclick={() => toggleTheme()}
          >
            <Icon name={theme === "dark" ? "sun" : "moon"} size={17} />
          </button>
        </div>
      </header>
    </div>
    <main class="nk-guest-main">
      {#if !ready}
        <div class="nk-guest-loading liquid-glass nk-materialize" role="status" aria-live="polite">
          <BrandMark size={40} />
          <p class="nk-muted">Nookrel</p>
        </div>
      {:else if isDraftTestRoute && DraftTestComp}
        <DraftTestComp {t} />
      {:else if isOAuthAuthorizeRoute && status?.authenticated && status.user && !status.user.must_change_password && OAuthConsentComp}
        <OAuthConsentComp
          {t}
          {locale}
          user={status.user}
          search={routeSearch}
        />
      {:else if status}
        {#if isOAuthAuthorizeRoute && !status.authenticated}
          <div class="nk-card nk-auth-card nk-oauth-notice liquid-glass nk-materialize" use:liquidGlass role="status" data-testid="oauth-login-required">
            <span class="nk-oauth-notice-icon" aria-hidden="true">
              <Icon name="info" size={18} />
            </span>
            <p class="nk-muted" style="margin: 0;">{t("oauth.consent.login_required")}</p>
          </div>
        {/if}
        <AuthFlow
          {t}
          {locale}
          {status}
          {routePath}
          onNavigate={navigate}
          onAuthenticated={handleAuthenticated}
          onInitialized={refreshAuthStatus}
        />
      {/if}
    </main>
  </div>
{/if}

<style>
  .nk-guest-shell {
    min-height: 100vh;
    display: flex;
    flex-direction: column;
  }

  .nk-guest-topbar-wrap {
    position: sticky;
    top: 0.75rem;
    z-index: 40;
    margin-bottom: 1.5rem;
  }

  .nk-guest-header {
    display: flex;
    flex-wrap: nowrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    padding: 0.5rem 0.6rem 0.5rem 0.9rem;
    border-radius: 9999px;
    margin-bottom: 0;
  }

  .nk-brand {
    display: inline-flex;
    align-items: center;
    gap: 0.6rem;
    min-width: 0;
  }

  .nk-brand-name {
    font-size: 1.02rem;
    font-weight: 700;
    letter-spacing: -0.02em;
    color: var(--nk-text);
    white-space: nowrap;
  }

  .nk-guest-controls {
    display: inline-flex;
    align-items: center;
    gap: 0.45rem;
    flex-shrink: 0;
  }

  .nk-locale-pills {
    display: inline-flex;
    align-items: center;
    gap: 0.2rem;
    padding: 0.2rem;
    border-radius: 9999px;
    background: var(--nk-surface-subtle);
  }

  .nk-locale-pill {
    font: inherit;
    font-size: 0.82rem;
    font-weight: 600;
    line-height: 1;
    padding: 0.42rem 0.78rem;
    border: none;
    border-radius: 9999px;
    background: transparent;
    color: var(--nk-text-muted);
    cursor: pointer;
    white-space: nowrap;
    transition: background 180ms ease, color 180ms ease, transform 100ms ease-out;
  }

  .nk-locale-pill:hover {
    color: var(--nk-text);
  }

  .nk-locale-pill:active {
    transform: scale(0.96);
  }

  .nk-locale-pill.is-active {
    background: var(--nk-accent);
    color: var(--nk-accent-text);
  }

  .nk-guest-icon-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 2.15rem;
    height: 2.15rem;
    padding: 0;
    border: none;
    border-radius: 9999px;
    background: var(--nk-surface-subtle);
    color: var(--nk-text);
    cursor: pointer;
    flex-shrink: 0;
    transition: background 180ms ease, color 180ms ease, transform 100ms ease-out;
  }

  .nk-guest-icon-btn:hover {
    background: var(--nk-surface-hover);
  }

  .nk-guest-icon-btn:active {
    transform: scale(0.95);
  }

  .nk-guest-main {
    flex: 1;
    display: flex;
    flex-direction: column;
    justify-content: center;
    padding-bottom: 2.5rem;
  }

  .nk-guest-loading {
    margin: 2rem auto;
    padding: 2rem 2.5rem;
    border-radius: 1.5rem;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 0.75rem;
  }

  .nk-guest-loading p {
    margin: 0;
    font-weight: 600;
    letter-spacing: -0.01em;
  }

  .nk-oauth-notice {
    display: flex;
    align-items: flex-start;
    gap: 0.65rem;
    padding: 0.9rem 1.1rem;
    border-radius: 1.1rem;
    margin-bottom: 0.75rem;
  }

  .nk-oauth-notice-icon {
    color: var(--nk-accent);
    flex-shrink: 0;
    margin-top: 0.1rem;
    display: inline-flex;
  }

  @media (max-width: 768px) {
    .nk-guest-header {
      border-radius: 1.25rem;
      padding: 0.5rem 0.65rem;
    }

    .nk-locale-pill {
      padding: 0.38rem 0.58rem;
      font-size: 0.78rem;
    }

    .nk-guest-main {
      justify-content: flex-start;
      padding-top: 0.5rem;
    }
  }
</style>

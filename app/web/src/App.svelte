<script lang="ts">
  import { onMount, type Component } from "svelte";
  import { apiRequest, setCsrfToken, type AuthStatus, type SessionUser } from "./api/client";
  import AuthFlow from "./auth/AuthFlow.svelte";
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

  const isOAuthAuthorizeRoute = $derived(routePath === "/oauth/authorize");

  const t = $derived((id: string, params?: Record<string, string | number | Date>) =>
    formatMessage(locale, catalog, id, params),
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
  <div class="nk-shell">
    <header class="nk-header">
      <strong>{ready ? t("app.shell.title") : "Nookrel"}</strong>
      <div role="group" aria-label={ready ? t("app.locale.label") : "Language"}>
        {#each SUPPORTED_LOCALES as loc (loc)}
          <button
            type="button"
            class="nk-button"
            data-testid={`locale-btn-${loc}`}
            aria-pressed={locale === loc}
            onclick={() => void handleLocaleClick(loc)}
          >
            {loc === "zh-CN" ? "简体中文" : "English"}
          </button>
        {/each}
      </div>
    </header>
    <main>
      {#if !ready}
        <p class="nk-muted">Nookrel</p>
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
          <div class="nk-card nk-auth-card" role="status" data-testid="oauth-login-required">
            <p class="nk-muted">{t("oauth.consent.login_required")}</p>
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

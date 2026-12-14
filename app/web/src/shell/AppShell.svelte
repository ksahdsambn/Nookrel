<script lang="ts">
  import { onMount, tick, type Component } from "svelte";
  import { apiRequest, type AuthStatus, type SessionUser } from "../api/client";
  import AccountSecurityPanel from "../auth/AccountSecurityPanel.svelte";
  import { SUPPORTED_LOCALES, type Locale } from "../i18n/index";
  import ViewStateBanner from "../ui/ViewStateBanner.svelte";
  import { SharedEventStream } from "../ui/eventStream";
  import { IdempotentSubmitter, resolveListState, resolveVisibleTitle, type UnifiedViewState } from "../ui/requestGuard";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  export interface UserPrefs {
    default_home: "projects" | "mine";
    avatar_color: string;
    avatar_initials: string;
    timezone: string;
  }

  let {
    t,
    locale,
    status,
    user,
    routePath,
    onNavigate,
    onSelectLocale,
    onLogout,
    onRefreshStatus,
  }: {
    t: Translator;
    locale: Locale;
    status: AuthStatus;
    user: SessionUser;
    routePath: string;
    onNavigate: (path: string, state?: Record<string, unknown>) => void;
    onSelectLocale: (next: Locale) => Promise<void>;
    onLogout: (allDevices: boolean) => Promise<void>;
    onRefreshStatus: () => Promise<void>;
  } = $props();

  let prefs = $state<UserPrefs>({
    default_home: "projects",
    avatar_color: "#1d4ed8",
    avatar_initials: "",
    timezone: "UTC",
  });

  // Utility panels
  let activeUtility = $state<"none" | "search" | "quick_create" | "notifications" | "avatar">("none");
  let aiOpen = $state(false);
  let lastFocusBeforeAi: HTMLElement | null = null;
  let isOffline = $state(typeof navigator !== "undefined" ? !navigator.onLine : false);
  let loadingPrefs = $state(true);
  let prefSaveState = $state<UnifiedViewState>("ready");
  let prefSavedNotice = $state(false);
  let timezoneDraft = $state("UTC");
  let cachedResourceTitle = $state<string | null>("Cached Sample Resource");
  const prefSubmitter = new IdempotentSubmitter("pref");

  // Per-section filter state preserved across deep navigation + Back
  let sectionFilters = $state<Record<string, string>>({
    projects: "",
    progress: "",
    activity: "",
    mine: "",
  });

  const primaryNav = [
    { id: "projects", path: "/projects", labelKey: "app.nav.projects" },
    { id: "progress", path: "/progress", labelKey: "app.nav.progress" },
    { id: "activity", path: "/activity", labelKey: "app.nav.activity" },
    { id: "mine", path: "/mine", labelKey: "app.nav.mine" },
  ] as const;

  const activeSection = $derived.by(() => {
    if (routePath.startsWith("/progress")) return "progress";
    if (routePath.startsWith("/activity")) return "activity";
    if (routePath.startsWith("/mine")) return "mine";
    if (routePath.startsWith("/account")) return "account";
    if (routePath.startsWith("/settings")) return "settings";
    if (routePath.startsWith("/admin")) return "admin";
    return "projects";
  });

  const detailViewState = $derived.by((): UnifiedViewState => {
    if (activeSection === "admin" && user.team_role !== "root_admin") return "forbidden";
    if (routePath.endsWith("/missing") || routePath.endsWith("/deleted")) return "not_found";
    if (routePath.endsWith("/readonly")) return "readonly";
    if (isOffline) return "offline";
    return "ready";
  });

  const visibleDetailTitle = $derived(resolveVisibleTitle(detailViewState, cachedResourceTitle));

  const listViewState = $derived.by((): UnifiedViewState => {
    const filter = sectionFilters[activeSection] ?? "";
    return resolveListState({
      loading: loadingPrefs,
      offline: isOffline,
      totalCount: 0,
      filteredCount: 0,
      hasFilter: filter.trim().length > 0,
    });
  });

  let SettingsComp = $state<Component<any> | null>(null);
  let ProjectsComp = $state<Component<any> | null>(null);
  let ProjectHomeComp = $state<Component<any> | null>(null);
  let ProgressComp = $state<Component<any> | null>(null);
  let ActivityComp = $state<Component<any> | null>(null);
  let MineComp = $state<Component<any> | null>(null);
  let searchDraft = $state("");

  // T044 SSE shared stream & notifications state
  interface NotificationItem {
    notif_uid: string;
    kind: string;
    title: string;
    detail: string;
    aggregate_count: number;
    read: boolean;
  }
  interface NotificationInboxData {
    unread_count: number;
    latest_seq: number;
    prefs: { muted: boolean; email_enabled: boolean };
    notifications: NotificationItem[];
  }
  let notifInbox = $state<NotificationInboxData>({
    unread_count: 0,
    latest_seq: 0,
    prefs: { muted: false, email_enabled: false },
    notifications: [],
  });
  let sseStream: SharedEventStream | null = null;

  async function loadNotifications(): Promise<void> {
    try {
      notifInbox = await apiRequest<NotificationInboxData>("/api/v1/notifications");
    } catch {
      // Ignore transient error.
    }
  }

  async function markNotifRead(notifUid: string): Promise<void> {
    try {
      await apiRequest(`/api/v1/notifications/${encodeURIComponent(notifUid)}/read`, {
        method: "POST",
        csrf: true,
        body: {},
      });
      await loadNotifications();
    } catch {
      // Ignore.
    }
  }

  async function markAllNotifsRead(): Promise<void> {
    try {
      await apiRequest("/api/v1/notifications/read-all", {
        method: "POST",
        csrf: true,
        body: {},
      });
      await loadNotifications();
    } catch {
      // Ignore.
    }
  }

  async function updateNotifPrefs(muted: boolean, emailEnabled: boolean): Promise<void> {
    try {
      const next = await apiRequest<{ muted: boolean; email_enabled: boolean }>("/api/v1/notifications/prefs", {
        method: "POST",
        csrf: true,
        body: { muted, email_enabled: emailEnabled },
      });
      notifInbox = { ...notifInbox, prefs: next };
    } catch {
      // Ignore.
    }
  }

  const activeProjectUid = $derived.by(() => {
    const m = /^\/projects\/(prj-[a-zA-Z0-9_-]+)/.exec(routePath);
    return m ? m[1] : null;
  });

  const breadcrumbs = $derived.by(() => {
    const items: Array<{ label: string; path: string }> = [];
    if (activeSection === "projects") items.push({ label: t("app.nav.projects"), path: "/projects" });
    else if (activeSection === "progress") items.push({ label: t("app.nav.progress"), path: "/progress" });
    else if (activeSection === "activity") items.push({ label: t("app.nav.activity"), path: "/activity" });
    else if (activeSection === "mine") items.push({ label: t("app.nav.mine"), path: "/mine" });
    else if (activeSection === "account") items.push({ label: t("auth.account.title"), path: "/account" });
    else if (activeSection === "settings") items.push({ label: t("settings.nav.title"), path: "/settings" });

    const parts = routePath.split("/").filter(Boolean);
    if (parts.length > 1) {
      items.push({ label: t("app.page.detail_title"), path: routePath });
    }
    return items;
  });

  const initials = $derived(
    prefs.avatar_initials.trim() || user.username.slice(0, 2).toUpperCase(),
  );

  $effect(() => {
    if (activeSection === "settings" && !SettingsComp) {
      void import("../settings/SettingsPage.svelte").then((m) => {
        SettingsComp = m.default;
      });
    }
    if (activeSection === "projects" && !ProjectsComp) {
      void import("../projects/ProjectsView.svelte").then((m) => {
        ProjectsComp = m.default;
      });
    }
    if (activeSection === "progress" && !ProgressComp) {
      void import("../progress/ProgressView.svelte").then((m) => {
        ProgressComp = m.default;
      });
    }
    if (activeSection === "activity" && !ActivityComp) {
      void import("../activity/ActivityView.svelte").then((m) => {
        ActivityComp = m.default;
      });
    }
    if (activeSection === "mine" && !MineComp) {
      void import("../mine/MineView.svelte").then((m) => {
        MineComp = m.default;
      });
    }
    if (activeProjectUid && !ProjectHomeComp) {
      void import("../projects/ProjectHome.svelte").then((m) => {
        ProjectHomeComp = m.default;
      });
    }
  });

  async function loadPreferences(): Promise<void> {
    loadingPrefs = true;
    try {
      const p = await apiRequest<UserPrefs>("/api/v1/preferences");
      prefs = p;
      timezoneDraft = p.timezone;
      if (routePath === "/" || routePath === "/login") {
        onNavigate(p.default_home === "mine" ? "/mine" : "/projects");
      }
    } catch {
      if (routePath === "/" || routePath === "/login") {
        onNavigate("/projects");
      }
    } finally {
      loadingPrefs = false;
    }
  }

  async function saveTimezonePreference(): Promise<void> {
    prefSavedNotice = false;
    const sig = `tz:${timezoneDraft.trim()}`;
    const res = await prefSubmitter.submit(sig, (idemKey) =>
      apiRequest<UserPrefs>("/api/v1/preferences", {
        method: "POST",
        csrf: true,
        idempotencyKey: idemKey,
        body: { timezone: timezoneDraft.trim() || "UTC" },
      }),
    );
    if (res.skippedDuplicate) return;
    if (res.ok && res.data) {
      prefs = res.data;
      prefSaveState = "ready";
      prefSavedNotice = true;
    } else {
      prefSaveState = !navigator.onLine || isOffline ? "offline" : "error";
    }
  }

  async function setDefaultHome(home: "projects" | "mine"): Promise<void> {
    try {
      const updated = await apiRequest<UserPrefs>("/api/v1/preferences", {
        method: "POST",
        csrf: true,
        body: { default_home: home },
      });
      prefs = updated;
    } catch {
      // keep existing state on error
    }
  }

  function toggleUtility(kind: "search" | "quick_create" | "notifications" | "avatar"): void {
    activeUtility = activeUtility === kind ? "none" : kind;
  }

  async function toggleAi(): Promise<void> {
    if (!aiOpen) {
      lastFocusBeforeAi = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      aiOpen = true;
    } else {
      aiOpen = false;
      await tick();
      if (lastFocusBeforeAi && lastFocusBeforeAi.isConnected) {
        lastFocusBeforeAi.focus();
      }
    }
  }

  function openDeepDetail(section: "projects" | "progress" | "activity" | "mine"): void {
    const returnState = {
      returnPath: `/${section}`,
      returnFilter: sectionFilters[section] ?? "",
      returnScrollY: window.scrollY,
    };
    window.history.replaceState(returnState, "", window.location.pathname);
    onNavigate(`/${section}/detail/sample`, returnState);
  }

  function goBack(): void {
    window.history.back();
  }

  onMount(() => {
    void loadPreferences();
    void loadNotifications().then(() => {
      sseStream = new SharedEventStream(notifInbox.latest_seq, {
        onNotification: () => {
          void loadNotifications();
        },
        onResync: () => {
          void loadNotifications();
        },
        onRevoked: () => {
          void onRefreshStatus();
        },
      });
      sseStream.start();
    });

    const onKeyDown = (ev: KeyboardEvent) => {
      if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "k") {
        ev.preventDefault();
        toggleUtility("search");
      } else if (ev.key === "Escape") {
        if (aiOpen) void toggleAi();
        else if (activeUtility !== "none") activeUtility = "none";
      }
    };
    const onPopState = (ev: PopStateEvent) => {
      const st = ev.state as { returnFilter?: string; returnScrollY?: number } | null;
      if (st && typeof st.returnFilter === "string") {
        const sec = window.location.pathname.split("/").filter(Boolean)[0] ?? "projects";
        if (sec in sectionFilters) {
          sectionFilters[sec] = st.returnFilter;
        }
      }
      if (st && typeof st.returnScrollY === "number") {
        window.scrollTo(0, st.returnScrollY);
      }
    };
    const onOnline = () => {
      isOffline = false;
    };
    const onOffline = () => {
      isOffline = true;
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("popstate", onPopState);
    window.addEventListener("online", onOnline);
    window.addEventListener("offline", onOffline);
    return () => {
      sseStream?.close();
      sseStream = null;
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("popstate", onPopState);
      window.removeEventListener("online", onOnline);
      window.removeEventListener("offline", onOffline);
    };
  });
</script>

<div class="nk-shell">
  <header class="nk-header">
    <div class="nk-row">
      <strong>{t("app.shell.title")}</strong>
      <nav aria-label={t("app.nav.primary_label")} data-testid="primary-nav">
        <ul class="nk-nav">
          {#each primaryNav as item (item.id)}
            <li>
              <a
                href={item.path}
                class="nk-nav-link"
                aria-current={activeSection === item.id ? "page" : undefined}
                onclick={(e) => {
                  e.preventDefault();
                  activeUtility = "none";
                  onNavigate(item.path);
                }}
              >
                {t(item.labelKey)}
              </a>
            </li>
          {/each}
        </ul>
      </nav>
    </div>

    <div class="nk-row" role="toolbar" aria-label={t("app.tools.label")} data-testid="utility-bar">
      <button
        type="button"
        class="nk-button"
        aria-expanded={activeUtility === "search"}
        data-testid="tool-search"
        onclick={() => toggleUtility("search")}
      >
        {t("app.tools.search")}
      </button>
      <button
        type="button"
        class="nk-button"
        aria-expanded={activeUtility === "quick_create"}
        data-testid="tool-quick-create"
        onclick={() => toggleUtility("quick_create")}
      >
        {t("app.tools.quick_create")}
      </button>
      <button
        type="button"
        class="nk-button"
        aria-pressed={aiOpen}
        data-testid="tool-ai"
        onclick={() => void toggleAi()}
      >
        {t("app.tools.ai")}
      </button>
      <button
        type="button"
        class="nk-button"
        aria-expanded={activeUtility === "notifications"}
        data-testid="tool-notifications"
        onclick={() => toggleUtility("notifications")}
      >
        {t("app.tools.notifications")}
        {#if notifInbox.unread_count > 0}
          <span class="nk-badge" data-testid="notif-unread-badge">{notifInbox.unread_count}</span>
        {/if}
      </button>
      <button
        type="button"
        class="nk-avatar-btn"
        style={`background:${prefs.avatar_color}`}
        aria-label={`${initials} ${t("app.tools.avatar_menu")}`}
        aria-expanded={activeUtility === "avatar"}
        data-testid="tool-avatar"
        onclick={() => toggleUtility("avatar")}
      >
        <span aria-hidden="true">{initials}</span>
      </button>
    </div>
  </header>

  {#if activeUtility === "search"}
    <section class="nk-popover" aria-label={t("app.tools.search")} data-testid="panel-search">
      <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
        <strong>{t("app.tools.search")}</strong>
        <button type="button" class="nk-button" onclick={() => (activeUtility = "none")}>
          {t("app.tools.close")}
        </button>
      </div>
      <input
        class="nk-input"
        type="search"
        aria-label={t("app.tools.search")}
        placeholder={t("app.tools.search_placeholder")}
        bind:value={searchDraft}
      />
      <p class="nk-muted" style="margin-top: 0.5rem;">{t("app.tools.search_unconnected")}</p>
    </section>
  {:else if activeUtility === "quick_create"}
    <section class="nk-popover" aria-label={t("app.tools.quick_create")} data-testid="panel-quick-create">
      <div class="nk-row" style="justify-content: space-between;">
        <strong>{t("app.tools.quick_create")}</strong>
        <button type="button" class="nk-button" onclick={() => (activeUtility = "none")}>
          {t("app.tools.close")}
        </button>
      </div>
      <p class="nk-muted">{t("app.tools.quick_create_hint")}</p>
    </section>
  {:else if activeUtility === "notifications"}
    <section class="nk-popover" aria-label={t("notif.drawer.title")} data-testid="panel-notifications">
      <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
        <strong>{t("notif.drawer.title")}</strong>
        <div class="nk-row">
          {#if notifInbox.unread_count > 0}
            <button type="button" class="nk-button" data-testid="notif-mark-all-btn" onclick={() => void markAllNotifsRead()}>
              {t("notif.drawer.mark_all")}
            </button>
          {/if}
          <button type="button" class="nk-button" onclick={() => (activeUtility = "none")}>
            {t("app.tools.close")}
          </button>
        </div>
      </div>

      <div class="nk-row" style="margin-bottom: 0.5rem;">
        <label class="nk-row">
          <input
            type="checkbox"
            checked={notifInbox.prefs.muted}
            data-testid="notif-mute-toggle"
            onchange={(e) => void updateNotifPrefs((e.currentTarget as HTMLInputElement).checked, notifInbox.prefs.email_enabled)}
          />
          <span>{t("notif.drawer.muted")}</span>
        </label>
        <label class="nk-row">
          <input
            type="checkbox"
            checked={notifInbox.prefs.email_enabled}
            data-testid="notif-email-toggle"
            onchange={(e) => void updateNotifPrefs(notifInbox.prefs.muted, (e.currentTarget as HTMLInputElement).checked)}
          />
          <span>{t("notif.drawer.email")}</span>
        </label>
      </div>

      {#if notifInbox.notifications.length === 0}
        <p class="nk-muted">{t("notif.drawer.empty")}</p>
      {:else}
        <ul class="nk-list" data-testid="notif-list">
          {#each notifInbox.notifications as n (n.notif_uid)}
            <li class="nk-list-item" data-testid={`notif-row-${n.notif_uid}`}>
              <div>
                <span class="nk-badge">{t(`notif.kind.${n.kind}`)}</span>
                <strong>{n.title}</strong>
                {#if n.aggregate_count > 1}
                  <span class="nk-muted">x{n.aggregate_count}</span>
                {/if}
              </div>
              {#if !n.read}
                <button type="button" class="nk-button" data-testid={`notif-read-${n.notif_uid}`} onclick={() => void markNotifRead(n.notif_uid)}>
                  {t("notif.drawer.mark_read")}
                </button>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {:else if activeUtility === "avatar"}
    <section class="nk-popover" aria-label={t("app.tools.avatar_menu")} data-testid="panel-avatar">
      <p data-testid="signed-in-banner">
        {t("auth.account.signed_in_as", { username: user.username, role: user.team_role })}
      </p>
      <div class="nk-row" style="margin-bottom: 0.75rem;">
        <span>{t("app.tools.default_home_label")}</span>
        <button
          type="button"
          class="nk-button"
          aria-pressed={prefs.default_home === "projects"}
          data-testid="default-home-projects"
          onclick={() => void setDefaultHome("projects")}
        >
          {t("app.tools.default_home_projects")}
        </button>
        <button
          type="button"
          class="nk-button"
          aria-pressed={prefs.default_home === "mine"}
          data-testid="default-home-mine"
          onclick={() => void setDefaultHome("mine")}
        >
          {t("app.tools.default_home_mine")}
        </button>
      </div>
      <div class="nk-row" style="margin-bottom: 0.75rem;" role="group" aria-label={t("app.locale.label")}>
        {#each SUPPORTED_LOCALES as loc (loc)}
          <button
            type="button"
            class="nk-button"
            aria-pressed={locale === loc}
            onclick={() => void onSelectLocale(loc)}
          >
            {loc === "zh-CN" ? "简体中文" : "English"}
          </button>
        {/each}
      </div>
      <div class="nk-row">
        <button
          type="button"
          class="nk-button"
          data-testid="open-settings-btn"
          onclick={() => {
            activeUtility = "none";
            onNavigate("/settings/profile");
          }}
        >
          {t("settings.nav.title")}
        </button>
        <button
          type="button"
          class="nk-button"
          data-testid="open-account-btn"
          onclick={() => {
            activeUtility = "none";
            onNavigate("/account");
          }}
        >
          {t("app.tools.open_account")}
        </button>
        <button type="button" class="nk-button" data-testid="logout-single" onclick={() => void onLogout(false)}>
          {t("auth.account.logout")}
        </button>
      </div>
    </section>
  {/if}

  <nav aria-label={t("app.nav.breadcrumbs")} class="nk-breadcrumbs" data-testid="breadcrumbs">
    {#each breadcrumbs as crumb, idx (`${idx}:${crumb.path}`)}
      {#if idx > 0}
        <span aria-hidden="true">/</span>
      {/if}
      <a
        href={crumb.path}
        class="nk-button-link"
        onclick={(e) => {
          e.preventDefault();
          onNavigate(crumb.path);
        }}
      >
        {crumb.label}
      </a>
    {/each}
  </nav>

  <div class={`nk-workspace-layout ${aiOpen ? "has-ai" : ""}`}>
    <main>
      {#if isOffline}
        <ViewStateBanner {t} state="offline" />
      {/if}
      {#if activeSection === "admin" && detailViewState === "forbidden"}
        <section class="nk-card" data-testid="forbidden-view">
          <ViewStateBanner {t} state="forbidden" />
        </section>
      {:else if activeSection === "settings" && SettingsComp}
        <SettingsComp
          {t}
          {locale}
          {status}
          {user}
          {prefs}
          {routePath}
          {onNavigate}
          {onSelectLocale}
          onPrefsUpdated={(next: UserPrefs) => {
            prefs = next;
            timezoneDraft = next.timezone;
          }}
          {onLogout}
          {onRefreshStatus}
        />
      {:else if activeProjectUid && ProjectHomeComp}
        <ProjectHomeComp
          {t}
          {locale}
          userUid={user.user_uid}
          projectUid={activeProjectUid}
          {routePath}
          {onNavigate}
        />
      {:else if activeSection === "projects" && !routePath.includes("/detail/") && ProjectsComp}
        <ProjectsComp
          {t}
          {user}
          bind:filterKeyword={sectionFilters.projects}
          {isOffline}
          onOpenProject={(uid: string) => onNavigate(`/projects/${uid}`)}
        />
      {:else if activeSection === "progress" && !routePath.includes("/detail/") && ProgressComp}
        <section class="nk-card" data-testid="section-progress">
          <h1>{t("app.page.progress_title")}</h1>
          <ProgressComp {t} {onNavigate} />
        </section>
      {:else if activeSection === "activity" && !routePath.includes("/detail/") && ActivityComp}
        <section class="nk-card" data-testid="section-activity">
          <h1>{t("app.page.activity_title")}</h1>
          <ActivityComp {t} isRootAdmin={user.team_role === "root_admin"} {onNavigate} />
        </section>
      {:else if activeSection === "mine" && !routePath.includes("/detail/") && MineComp}
        <section class="nk-card" data-testid="section-mine">
          <h1>{t("app.page.mine_title")}</h1>
          <MineComp {t} onSetDefaultHome={setDefaultHome} {onNavigate} />
          <form
            onsubmit={(e) => {
              e.preventDefault();
              void saveTimezonePreference();
            }}
            style="margin-top: 1rem; max-width: 24rem;"
            data-testid="pref-retry-form"
          >
            <div class="nk-field">
              <label for="nk-tz-input">{t("ui.state.timezone_label")}</label>
              <input
                id="nk-tz-input"
                class="nk-input"
                type="text"
                data-testid="tz-input"
                bind:value={timezoneDraft}
                oninput={() => prefSubmitter.markEdited()}
              />
            </div>
            {#if prefSaveState === "offline" || prefSaveState === "error"}
              <ViewStateBanner
                {t}
                state={prefSaveState}
                onRetry={() => void saveTimezonePreference()}
              />
            {/if}
            {#if prefSavedNotice}
              <p class="nk-alert-success" role="status" data-testid="pref-saved-notice">
                {t("ui.state.saved")}
              </p>
            {/if}
            <button type="submit" class="nk-button nk-button-primary" data-testid="save-pref-btn">
              {t("ui.state.save_pref_btn")}
            </button>
          </form>
        </section>
      {:else if activeSection === "account"}
        <AccountSecurityPanel {t} {status} {user} {onLogout} {onRefreshStatus} />
      {:else if routePath.includes("/detail/")}
        <section class="nk-card" data-testid="deep-detail-view">
          {#if detailViewState === "forbidden" || detailViewState === "not_found"}
            <ViewStateBanner {t} state={detailViewState} />
          {:else}
            <h1>{t("app.page.detail_title")}</h1>
            {#if visibleDetailTitle}
              <p class="nk-muted" data-testid="detail-title">{visibleDetailTitle}</p>
            {/if}
            {#if detailViewState === "readonly"}
              <ViewStateBanner {t} state="readonly" />
            {/if}
            <p class="nk-mono">{t("app.page.detail_path", { path: routePath })}</p>
          {/if}
          <button type="button" class="nk-button" data-testid="back-btn" onclick={goBack}>
            {t("app.nav.back")}
          </button>
        </section>
      {:else}
        <section class="nk-card" data-testid={`section-${activeSection}`}>
          <h1>
            {activeSection === "projects"
              ? t("app.page.projects_title")
              : activeSection === "progress"
                ? t("app.page.progress_title")
                : activeSection === "activity"
                  ? t("app.page.activity_title")
                  : t("app.page.mine_title")}
          </h1>
          <div class="nk-field" style="max-width: 24rem;">
            <label for="nk-section-filter">{t("app.page.filter_label")}</label>
            <input
              id="nk-section-filter"
              class="nk-input"
              type="text"
              data-testid="section-filter-input"
              bind:value={sectionFilters[activeSection]}
            />
          </div>
          {#if sectionFilters[activeSection]?.trim()}
            <ViewStateBanner {t} state="no_match" />
          {:else if listViewState === "loading"}
            <ViewStateBanner {t} state="loading" />
          {:else}
            <ViewStateBanner
              {t}
              state="empty"
              detail={activeSection === "projects"
                ? t("app.page.projects_empty")
                : activeSection === "progress"
                  ? t("app.page.progress_empty")
                  : activeSection === "activity"
                    ? t("app.page.activity_empty")
                    : t("app.page.mine_empty")}
            />
          {/if}
          {#if activeSection === "mine"}
            <form
              onsubmit={(e) => {
                e.preventDefault();
                void saveTimezonePreference();
              }}
              style="margin-top: 1rem; max-width: 24rem;"
              data-testid="pref-retry-form"
            >
              <div class="nk-field">
                <label for="nk-tz-input">{t("ui.state.timezone_label")}</label>
                <input
                  id="nk-tz-input"
                  class="nk-input"
                  type="text"
                  data-testid="tz-input"
                  bind:value={timezoneDraft}
                  oninput={() => prefSubmitter.markEdited()}
                />
              </div>
              {#if prefSaveState === "offline" || prefSaveState === "error"}
                <ViewStateBanner
                  {t}
                  state={prefSaveState}
                  onRetry={() => void saveTimezonePreference()}
                />
              {/if}
              {#if prefSavedNotice}
                <p class="nk-alert-success" role="status" data-testid="pref-saved-notice">
                  {t("ui.state.saved")}
                </p>
              {/if}
              <button type="submit" class="nk-button nk-button-primary" data-testid="save-pref-btn">
                {t("ui.state.save_pref_btn")}
              </button>
            </form>
          {/if}
          <button
            type="button"
            class="nk-button"
            style="margin-top: 0.75rem;"
            data-testid="open-deep-detail"
            onclick={() => openDeepDetail(activeSection as "projects" | "progress" | "activity" | "mine")}
          >
            {t("app.page.open_detail_sample")}
          </button>
        </section>
      {/if}
    </main>

    {#if aiOpen}
      <aside class="nk-ai-panel" aria-label={t("app.tools.ai_title")} data-testid="ai-panel">
        <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.75rem;">
          <strong>{t("app.tools.ai_title")}</strong>
          <button type="button" class="nk-button" data-testid="close-ai-btn" onclick={() => void toggleAi()}>
            {t("app.tools.close")}
          </button>
        </div>
        <p class="nk-muted">{t("app.tools.ai_unconnected")}</p>
      </aside>
    {/if}
  </div>
</div>

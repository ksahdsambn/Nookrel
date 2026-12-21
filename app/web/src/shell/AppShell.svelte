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

  function readPlanUidFromSearch(): string | null {
    if (typeof window === "undefined") return null;
    const raw = new URLSearchParams(window.location.search).get("plan")?.trim() ?? "";
    return raw.length > 0 ? raw : null;
  }

  function readRunUidFromSearch(): string | null {
    if (typeof window === "undefined") return null;
    const raw = new URLSearchParams(window.location.search).get("run")?.trim() ?? "";
    return raw.length > 0 ? raw : null;
  }

  // Utility panels
  const initialQueryPlanUid = readPlanUidFromSearch();
  const initialQueryRunUid = readRunUidFromSearch();
  let activeUtility = $state<"none" | "search" | "quick_create" | "notifications" | "avatar">("none");
  let aiOpen = $state(Boolean(initialQueryPlanUid || initialQueryRunUid));
  let aiInitialSessionUid = $state<string | null>(null);
  let aiInitialPlanUid = $state<string | null>(initialQueryPlanUid);
  let aiInitialRunUid = $state<string | null>(initialQueryRunUid);
  let lastHandledQueryPlanUid: string | null = initialQueryPlanUid;
  let lastHandledQueryRunUid: string | null = initialQueryRunUid;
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
  let SearchPanelComp = $state<Component<any> | null>(null);
  let QuickCreateComp = $state<Component<any> | null>(null);
  let AiSidebarComp = $state<Component<any> | null>(null);
  let searchDraft = $state("");
  let searchTypeFilter = $state("");
  let searchProjectFilter = $state("");
  let searchUpdatedFilter = $state("");
  let searchMemberFilter = $state("");
  let returnSearchAvailable = $state(false);
  let returnSearchOriginPath = $state<string | null>(null);

  async function ensureSearchPanelLoaded(): Promise<void> {
    if (!SearchPanelComp) {
      try {
        const m = await import("../search/GlobalSearchPanel.svelte");
        SearchPanelComp = m.default;
      } catch {
        // Ignore aborted chunk preloads during route navigation.
      }
    }
  }

  async function ensureQuickCreateLoaded(): Promise<void> {
    if (!QuickCreateComp) {
      try {
        const m = await import("./QuickCreatePanel.svelte");
        QuickCreateComp = m.default;
      } catch {
        // Ignore aborted chunk preloads during route navigation.
      }
    }
  }

  async function ensureAiSidebarLoaded(): Promise<void> {
    if (!AiSidebarComp) {
      try {
        const m = await import("../ai/AiSidebar.svelte");
        AiSidebarComp = m.default;
      } catch {
        // Ignore aborted chunk preloads during route navigation.
      }
    }
  }

  function openProjectSearch(puid: string): void {
    searchProjectFilter = puid;
    activeUtility = "search";
    void ensureSearchPanelLoaded();
  }

  function handleOpenSearchHit(hit: {
    resource_type: string;
    resource_uid: string;
    parent_uid: string;
    project_uid: string;
  }): void {
    returnSearchAvailable = true;
    returnSearchOriginPath = routePath;
    activeUtility = "none";
    const puid = encodeURIComponent(hit.project_uid);
    let dest = `/projects/${puid}`;
    if (hit.resource_type === "task") {
      dest = `/projects/${puid}/tasks/${encodeURIComponent(hit.resource_uid)}`;
    } else if (hit.resource_type === "comment" && hit.parent_uid) {
      dest = `/projects/${puid}/tasks/${encodeURIComponent(hit.parent_uid)}`;
    } else if (hit.resource_type === "doc") {
      dest = `/projects/${puid}/docs/${encodeURIComponent(hit.resource_uid)}`;
    } else if (hit.resource_type === "table") {
      dest = `/projects/${puid}/tables/${encodeURIComponent(hit.resource_uid)}`;
    } else if (hit.resource_type === "record" && hit.parent_uid) {
      dest = `/projects/${puid}/tables/${encodeURIComponent(hit.parent_uid)}?record=${encodeURIComponent(hit.resource_uid)}`;
    } else if (hit.resource_type === "workbook") {
      dest = `/projects/${puid}/tables?workbook=${encodeURIComponent(hit.resource_uid)}`;
    } else if (hit.resource_type === "file") {
      dest = `/projects/${puid}/files`;
    }
    onNavigate(dest);
  }

  function handleReturnToSearch(): void {
    const back = returnSearchOriginPath;
    returnSearchAvailable = false;
    returnSearchOriginPath = null;
    if (back && back !== routePath) {
      onNavigate(back);
    }
    activeUtility = "search";
    void ensureSearchPanelLoaded();
  }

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
      void import("../settings/SettingsPage.svelte")
        .then((m) => {
          SettingsComp = m.default;
        })
        .catch(() => {});
    }
    if (activeSection === "projects" && !ProjectsComp) {
      void import("../projects/ProjectsView.svelte")
        .then((m) => {
          ProjectsComp = m.default;
        })
        .catch(() => {});
    }
    if (activeSection === "progress" && !ProgressComp) {
      void import("../progress/ProgressView.svelte")
        .then((m) => {
          ProgressComp = m.default;
        })
        .catch(() => {});
    }
    if (activeSection === "activity" && !ActivityComp) {
      void import("../activity/ActivityView.svelte")
        .then((m) => {
          ActivityComp = m.default;
        })
        .catch(() => {});
    }
    if (activeSection === "mine" && !MineComp) {
      void import("../mine/MineView.svelte")
        .then((m) => {
          MineComp = m.default;
        })
        .catch(() => {});
    }
    if (activeProjectUid && !ProjectHomeComp) {
      void import("../projects/ProjectHome.svelte")
        .then((m) => {
          ProjectHomeComp = m.default;
        })
        .catch(() => {});
    }
    if (aiOpen && !AiSidebarComp) {
      void ensureAiSidebarLoaded();
    }
  });

  function syncPlanFromLocation(): void {
    const queryPlanUid = readPlanUidFromSearch();
    if (!queryPlanUid) {
      lastHandledQueryPlanUid = null;
    } else if (queryPlanUid !== lastHandledQueryPlanUid) {
      lastHandledQueryPlanUid = queryPlanUid;
      aiInitialPlanUid = queryPlanUid;
      aiOpen = true;
      void ensureAiSidebarLoaded();
    }
    const queryRunUid = readRunUidFromSearch();
    if (!queryRunUid) {
      lastHandledQueryRunUid = null;
    } else if (queryRunUid !== lastHandledQueryRunUid) {
      lastHandledQueryRunUid = queryRunUid;
      aiInitialRunUid = queryRunUid;
      aiOpen = true;
      void ensureAiSidebarLoaded();
    }
  }

  $effect(() => {
    void routePath;
    syncPlanFromLocation();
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
    if (activeUtility === "search") {
      void ensureSearchPanelLoaded();
    } else if (activeUtility === "quick_create") {
      void ensureQuickCreateLoaded();
    }
  }

  async function closeAi(): Promise<void> {
    aiOpen = false;
    aiInitialPlanUid = null;
    aiInitialRunUid = null;
    lastHandledQueryPlanUid = null;
    lastHandledQueryRunUid = null;
    await tick();
    if (lastFocusBeforeAi && lastFocusBeforeAi.isConnected) {
      lastFocusBeforeAi.focus({ preventScroll: true });
    }
  }

  async function toggleAi(): Promise<void> {
    if (!aiOpen) {
      lastFocusBeforeAi = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      aiOpen = true;
      void ensureAiSidebarLoaded();
    } else {
      await closeAi();
    }
  }

  function openAiSession(sessionUid: string): void {
    if (!aiOpen) {
      lastFocusBeforeAi = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    }
    aiInitialSessionUid = sessionUid;
    aiOpen = true;
    void ensureAiSidebarLoaded();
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
    syncPlanFromLocation();
    if (aiOpen && !AiSidebarComp) {
      void ensureAiSidebarLoaded();
    }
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

    let imeComposing = false;
    const onCompositionStart = () => {
      imeComposing = true;
    };
    const onCompositionEnd = () => {
      imeComposing = false;
    };
    const onKeyDown = (ev: KeyboardEvent) => {
      const composing = imeComposing || ev.isComposing || ev.keyCode === 229;
      if (composing && ev.key === "Enter") {
        const target = ev.target as HTMLElement | null;
        if (target && target.tagName === "INPUT" && target.closest("form")) {
          ev.preventDefault();
        }
        return;
      }
      if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "k") {
        ev.preventDefault();
        toggleUtility("search");
      } else if (ev.key === "Escape") {
        if (composing) return;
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
      syncPlanFromLocation();
    };
    const onOnline = () => {
      isOffline = false;
    };
    const onOffline = () => {
      isOffline = true;
    };
    window.addEventListener("compositionstart", onCompositionStart, true);
    window.addEventListener("compositionend", onCompositionEnd, true);
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("popstate", onPopState);
    window.addEventListener("online", onOnline);
    window.addEventListener("offline", onOffline);
    return () => {
      sseStream?.close();
      sseStream = null;
      window.removeEventListener("compositionstart", onCompositionStart, true);
      window.removeEventListener("compositionend", onCompositionEnd, true);
      window.removeEventListener("keydown", onKeyDown, true);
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
        data-testid="topbar-ai-btn"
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
    {#if SearchPanelComp}
      <SearchPanelComp
        {t}
        query={searchDraft}
        typeFilter={searchTypeFilter}
        projectFilter={searchProjectFilter}
        updatedFilter={searchUpdatedFilter}
        memberFilter={searchMemberFilter}
        onUpdateFilters={(next: {
          query: string;
          typeFilter: string;
          projectFilter: string;
          updatedFilter: string;
          memberFilter: string;
        }) => {
          searchDraft = next.query;
          searchTypeFilter = next.typeFilter;
          searchProjectFilter = next.projectFilter;
          searchUpdatedFilter = next.updatedFilter;
          searchMemberFilter = next.memberFilter;
        }}
        onOpenHit={handleOpenSearchHit}
        onClose={() => (activeUtility = "none")}
      />
    {:else}
      <section class="nk-popover" aria-label={t("app.tools.search")} data-testid="panel-search">
        <p class="nk-muted">{t("search.state.loading")}</p>
      </section>
    {/if}
  {:else if activeUtility === "quick_create"}
    {#if QuickCreateComp}
      <QuickCreateComp
        {t}
        defaultProjectUid={activeProjectUid}
        onCreatedNavigate={(path: string) => onNavigate(path)}
        onClose={() => (activeUtility = "none")}
      />
    {:else}
      <section class="nk-popover" aria-label={t("app.tools.quick_create")} data-testid="panel-quick-create">
        <p class="nk-muted">{t("system.status.loading")}</p>
      </section>
    {/if}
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
              <div class="nk-row">
                {#if n.kind === "ai_pending_approval"}
                  <button
                    type="button"
                    class="nk-button"
                    data-testid={`notif-open-approvals-${n.notif_uid}`}
                    onclick={() => {
                      activeUtility = "none";
                      onNavigate("/mine");
                    }}
                  >
                    {t("notif.action.open_pending_approvals")}
                  </button>
                {/if}
                {#if !n.read}
                  <button type="button" class="nk-button" data-testid={`notif-read-${n.notif_uid}`} onclick={() => void markNotifRead(n.notif_uid)}>
                    {t("notif.drawer.mark_read")}
                  </button>
                {/if}
              </div>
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
        {#if user.team_role === "root_admin"}
          <button
            type="button"
            class="nk-button"
            data-testid="open-settings-agents-btn"
            onclick={() => {
              activeUtility = "none";
              onNavigate("/settings/agents");
            }}
          >
            {t("settings.nav.agents")}
          </button>
          <button
            type="button"
            class="nk-button"
            data-testid="open-settings-api-btn"
            onclick={() => {
              activeUtility = "none";
              onNavigate("/settings/api");
            }}
          >
            {t("settings.nav.api")}
          </button>
          <button
            type="button"
            class="nk-button"
            data-testid="open-settings-automations-btn"
            onclick={() => {
              activeUtility = "none";
              onNavigate("/settings/automations");
            }}
          >
            {t("settings.nav.automations")}
          </button>
          <button
            type="button"
            class="nk-button"
            data-testid="open-settings-migration-btn"
            onclick={() => {
              activeUtility = "none";
              onNavigate("/settings/migration");
            }}
          >
            {t("settings.nav.migration")}
          </button>
          <button
            type="button"
            class="nk-button"
            data-testid="open-settings-backups-btn"
            onclick={() => {
              activeUtility = "none";
              onNavigate("/settings/backups");
            }}
          >
            {t("settings.nav.backups")}
          </button>
          <button
            type="button"
            class="nk-button"
            data-testid="open-settings-status-btn"
            onclick={() => {
              activeUtility = "none";
              onNavigate("/settings/status");
            }}
          >
            {t("settings.nav.status")}
          </button>
        {/if}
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
    {#if returnSearchAvailable}
      <button
        type="button"
        class="nk-button"
        style="margin-right: 0.5rem;"
        data-testid="return-to-search"
        onclick={handleReturnToSearch}
      >
        {t("search.action.return_to_results")}
      </button>
    {/if}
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
        {#key activeProjectUid}
          <ProjectHomeComp
            {t}
            {locale}
            userUid={user.user_uid}
            projectUid={activeProjectUid}
            {routePath}
            {onNavigate}
            onOpenProjectSearch={openProjectSearch}
          />
        {/key}
      {:else if activeSection === "projects" && !routePath.includes("/detail/") && ProjectsComp}
        <ProjectsComp
          {t}
          {locale}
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
          <MineComp {t} {locale} onSetDefaultHome={setDefaultHome} {onNavigate} onResumeAiSession={openAiSession} />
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
      {#if AiSidebarComp}
        <AiSidebarComp
          {t}
          {locale}
          projectUid={activeProjectUid}
          initialSessionUid={aiInitialSessionUid}
          initialPlanUid={aiInitialPlanUid}
          initialRunUid={aiInitialRunUid}
          onClose={() => void closeAi()}
        />
      {:else}
        <aside class="nk-ai-panel" aria-label={t("ai.sidebar.title")} data-testid="ai-sidebar">
          <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.75rem;">
            <strong>{t("ai.sidebar.title")}</strong>
            <button type="button" class="nk-button" data-testid="ai-close-btn" onclick={() => void closeAi()}>
              {t("ai.sidebar.close")}
            </button>
          </div>
          {#if aiInitialPlanUid}
            <section
              class="nk-plan-drawer"
              aria-label={t("ai.plan.title")}
              data-testid="ai-change-plan-drawer"
            >
              <p class="nk-muted">{t("system.status.loading")}</p>
            </section>
          {:else}
            <p class="nk-muted">{t("system.status.loading")}</p>
          {/if}
        </aside>
      {/if}
    {/if}
  </div>
</div>

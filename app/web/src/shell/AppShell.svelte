<script lang="ts">
  import { onMount, tick, type Component } from "svelte";
  import { cubicOut } from "svelte/easing";
  import { fade, fly } from "svelte/transition";
  import { apiRequest, type AuthStatus, type SessionUser } from "../api/client";
  import AccountSecurityPanel from "../auth/AccountSecurityPanel.svelte";
  import { SUPPORTED_LOCALES, type Locale } from "../i18n/index";
  import BrandMark from "../ui/BrandMark.svelte";
  import Icon, { type IconName } from "../ui/Icon.svelte";
  import ViewStateBanner from "../ui/ViewStateBanner.svelte";
  import { SharedEventStream } from "../ui/eventStream";
  import { liquidGlass } from "../ui/liquidGlass";
  import { IdempotentSubmitter, resolveListState, resolveVisibleTitle, type UnifiedViewState } from "../ui/requestGuard";
  import { getTheme, subscribeTheme, toggleTheme, type ThemeMode } from "../ui/theme";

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
  let theme = $state<ThemeMode>(getTheme());
  let headerWrapEl = $state<HTMLElement | null>(null);
  let navListEl = $state<HTMLUListElement | null>(null);
  let navLinkEls = $state<Array<HTMLAnchorElement | null>>([null, null, null, null]);
  let indicatorStyle = $state({ left: 0, top: 0, width: 0, height: 0, visible: false });
  let reducedMotion = $state(
    typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches,
  );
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

  const primaryNav: ReadonlyArray<{
    id: "projects" | "progress" | "activity" | "mine";
    path: string;
    labelKey: string;
    icon: IconName;
  }> = [
    { id: "projects", path: "/projects", labelKey: "app.nav.projects", icon: "projects" },
    { id: "progress", path: "/progress", labelKey: "app.nav.progress", icon: "progress" },
    { id: "activity", path: "/activity", labelKey: "app.nav.activity", icon: "activity" },
    { id: "mine", path: "/mine", labelKey: "app.nav.mine", icon: "mine" },
  ];

  const themeToggleLabel = $derived(
    theme === "dark" ? t("app.theme.toggle_to_light") : t("app.theme.toggle_to_dark"),
  );

  const activeNavIndex = $derived(primaryNav.findIndex((item) => item.id === activeSection));

  function updateNavIndicator(): void {
    if (!navListEl || activeNavIndex < 0) {
      indicatorStyle = { ...indicatorStyle, visible: false };
      return;
    }
    const el = navLinkEls[activeNavIndex];
    if (!el) {
      indicatorStyle = { ...indicatorStyle, visible: false };
      return;
    }
    const navRect = navListEl.getBoundingClientRect();
    const elRect = el.getBoundingClientRect();
    indicatorStyle = {
      left: elRect.left - navRect.left - navListEl.clientLeft,
      top: elRect.top - navRect.top - navListEl.clientTop,
      width: elRect.width,
      height: elRect.height,
      visible: elRect.width > 0,
    };
  }

  function pickContrastInk(hex: string): string {
    const m = /^#?([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(hex.trim());
    if (!m) return "#ffffff";
    let raw = m[1]!;
    if (raw.length === 3) raw = raw.split("").map((c) => c + c).join("");
    const toLin = (c: number) => {
      const s = c / 255;
      return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
    };
    const r = toLin(parseInt(raw.slice(0, 2), 16));
    const g = toLin(parseInt(raw.slice(2, 4), 16));
    const b = toLin(parseInt(raw.slice(4, 6), 16));
    const lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    const contrastWhite = (1.0 + 0.05) / (lum + 0.05);
    const contrastDark = (lum + 0.05) / (0.0066 + 0.05);
    return contrastDark > contrastWhite ? "#051322" : "#ffffff";
  }

  const avatarInk = $derived(pickContrastInk(prefs.avatar_color));

  $effect(() => {
    void activeNavIndex;
    void locale;
    void routePath;
    void tick().then(() => updateNavIndicator());
  });

  const viewKey = $derived.by(() => {
    if (activeSection === "admin" && detailViewState === "forbidden") return "admin-forbidden";
    if (activeSection === "settings") return "settings";
    if (activeProjectUid) return `project:${activeProjectUid}`;
    if (routePath.includes("/detail/")) return `detail:${routePath}`;
    return `section:${activeSection}`;
  });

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

  const adminSettingsLinks = $derived([
    { id: "agents", path: "/settings/agents", labelKey: "settings.nav.agents", icon: "cpu" as IconName, testId: "open-settings-agents-btn" },
    { id: "api", path: "/settings/api", labelKey: "settings.nav.api", icon: "key" as IconName, testId: "open-settings-api-btn" },
    { id: "automations", path: "/settings/automations", labelKey: "settings.nav.automations", icon: "refresh" as IconName, testId: "open-settings-automations-btn" },
    { id: "migration", path: "/settings/migration", labelKey: "settings.nav.migration", icon: "globe" as IconName, testId: "open-settings-migration-btn" },
    { id: "backups", path: "/settings/backups", labelKey: "settings.nav.backups", icon: "shield" as IconName, testId: "open-settings-backups-btn" },
    { id: "status", path: "/settings/status", labelKey: "settings.nav.status", icon: "info" as IconName, testId: "open-settings-status-btn" },
  ]);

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
    const unsubTheme = subscribeTheme((next) => {
      theme = next;
    });
    const mq = window.matchMedia("(prefers-reduced-motion: reduce)");
    reducedMotion = mq.matches;
    const onMotionChange = (ev: MediaQueryListEvent) => {
      reducedMotion = ev.matches;
    };
    mq.addEventListener("change", onMotionChange);

    let navObserver: ResizeObserver | null = null;
    if (navListEl && typeof ResizeObserver !== "undefined") {
      navObserver = new ResizeObserver(() => updateNavIndicator());
      navObserver.observe(navListEl);
    }
    void tick().then(() => updateNavIndicator());
    if (typeof document !== "undefined" && document.fonts?.ready) {
      void document.fonts.ready.then(() => updateNavIndicator());
    }

    const onPointerDownOutside = (ev: PointerEvent) => {
      if (activeUtility === "none") return;
      const target = ev.target as Node | null;
      if (headerWrapEl && target && !headerWrapEl.contains(target)) {
        activeUtility = "none";
      }
    };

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
        if (composing || ev.defaultPrevented) return;
        const hadModalDialog = Boolean(document.querySelector('[role="dialog"][aria-modal="true"]'));
        queueMicrotask(() => {
          if (ev.defaultPrevented || hadModalDialog) return;
          if (activeUtility !== "none") activeUtility = "none";
          else if (aiOpen) void toggleAi();
        });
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
    const onResize = () => updateNavIndicator();
    window.addEventListener("pointerdown", onPointerDownOutside, true);
    window.addEventListener("compositionstart", onCompositionStart, true);
    window.addEventListener("compositionend", onCompositionEnd, true);
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("popstate", onPopState);
    window.addEventListener("online", onOnline);
    window.addEventListener("offline", onOffline);
    window.addEventListener("resize", onResize);
    return () => {
      unsubTheme();
      mq.removeEventListener("change", onMotionChange);
      navObserver?.disconnect();
      sseStream?.close();
      sseStream = null;
      window.removeEventListener("pointerdown", onPointerDownOutside, true);
      window.removeEventListener("compositionstart", onCompositionStart, true);
      window.removeEventListener("compositionend", onCompositionEnd, true);
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("popstate", onPopState);
      window.removeEventListener("online", onOnline);
      window.removeEventListener("offline", onOffline);
      window.removeEventListener("resize", onResize);
    };
  });
</script>

<div class="nk-shell nk-app-shell">
  <div class="nk-topbar-sticky" bind:this={headerWrapEl}>
    <header class="nk-header nk-pill-header liquid-glass" use:liquidGlass>
      <div class="nk-header-brand">
        <a
          href={prefs.default_home === "mine" ? "/mine" : "/projects"}
          class="nk-brand-link"
          onclick={(e) => {
            e.preventDefault();
            activeUtility = "none";
            onNavigate(prefs.default_home === "mine" ? "/mine" : "/projects");
          }}
        >
          <BrandMark size={30} />
          <strong class="nk-brand-wordmark">{t("app.shell.title")}</strong>
        </a>
      </div>

      <nav aria-label={t("app.nav.primary_label")} data-testid="primary-nav" class="nk-primary-nav">
        <ul class={`nk-nav nk-pill-nav ${indicatorStyle.visible ? "has-indicator" : ""}`} bind:this={navListEl}>
          <span
            class="nk-nav-indicator"
            aria-hidden="true"
            style={`transform: translate3d(${indicatorStyle.left}px, ${indicatorStyle.top}px, 0); width: ${indicatorStyle.width}px; height: ${indicatorStyle.height}px; opacity: ${indicatorStyle.visible ? 1 : 0};`}
          ></span>
          {#each primaryNav as item, idx (item.id)}
            <li class="nk-pill-nav-item">
              <a
                bind:this={navLinkEls[idx]}
                href={item.path}
                class="nk-nav-link nk-pill-nav-link"
                aria-current={activeSection === item.id ? "page" : undefined}
                onclick={(e) => {
                  e.preventDefault();
                  activeUtility = "none";
                  onNavigate(item.path);
                }}
              >
                <Icon name={item.icon} size={15} strokeWidth={1.85} class="nk-nav-icon" />{t(item.labelKey)}
              </a>
            </li>
          {/each}
        </ul>
      </nav>

      <div class="nk-utility-bar" role="toolbar" aria-label={t("app.tools.label")} data-testid="utility-bar">
        <button
          type="button"
          class={`nk-tool-btn nk-tool-search ${activeUtility === "search" ? "is-active" : ""}`}
          aria-expanded={activeUtility === "search"}
          aria-label={`${t("app.tools.search")} ⌘K`}
          title={`${t("app.tools.search")} ⌘K`}
          data-testid="tool-search"
          onclick={() => toggleUtility("search")}
        >
          <Icon name="search" size={16} />
          <span class="nk-tool-text">{t("app.tools.search")}</span>
          <kbd class="nk-tool-kbd liquid-glass-chip" aria-hidden="true">⌘K</kbd>
        </button>

        <button
          type="button"
          class={`nk-tool-btn nk-tool-icon-btn ${activeUtility === "quick_create" ? "is-active" : ""}`}
          aria-expanded={activeUtility === "quick_create"}
          aria-label={t("app.tools.quick_create")}
          title={t("app.tools.quick_create")}
          data-testid="tool-quick-create"
          onclick={() => toggleUtility("quick_create")}
        >
          <Icon name="plus" size={17} strokeWidth={2} />
        </button>

        <button
          type="button"
          class={`nk-tool-btn nk-tool-ai ${aiOpen ? "liquid-glass-ai is-active" : ""}`}
          aria-pressed={aiOpen}
          aria-label={t("app.tools.ai")}
          title={t("app.tools.ai")}
          data-testid="topbar-ai-btn"
          onclick={() => void toggleAi()}
        >
          <Icon name="sparkles" size={16} />
          <span class="nk-tool-text-ai">{t("app.tools.ai")}</span>
        </button>

        <button
          type="button"
          class={`nk-tool-btn nk-tool-icon-btn nk-notif-btn ${activeUtility === "notifications" ? "is-active" : ""}`}
          aria-expanded={activeUtility === "notifications"}
          aria-label={notifInbox.unread_count > 0 ? `${t("app.tools.notifications")} ${notifInbox.unread_count}` : t("app.tools.notifications")}
          title={t("app.tools.notifications")}
          data-testid="tool-notifications"
          onclick={() => toggleUtility("notifications")}
        >
          <Icon name="bell" size={17} />
          {#if notifInbox.unread_count > 0}
            <span class="nk-notif-badge" data-testid="notif-unread-badge">{notifInbox.unread_count}</span>
          {/if}
        </button>

        <button
          type="button"
          class="nk-tool-btn nk-tool-icon-btn"
          aria-label={themeToggleLabel}
          title={themeToggleLabel}
          data-testid="theme-toggle"
          onclick={() => toggleTheme()}
        >
          <Icon name={theme === "dark" ? "sun" : "moon"} size={17} />
        </button>

        <button
          type="button"
          class={`nk-avatar-btn nk-shell-avatar ${activeUtility === "avatar" ? "is-active" : ""}`}
          style={`background: ${prefs.avatar_color}; color: ${avatarInk};`}
          aria-label={`${initials} ${t("app.tools.avatar_menu")}`}
          aria-expanded={activeUtility === "avatar"}
          data-testid="tool-avatar"
          onclick={() => toggleUtility("avatar")}
        >
          <span aria-hidden="true">{initials}</span>
          <span class="nk-avatar-online-dot" aria-hidden="true"></span>
        </button>
      </div>
    </header>

    {#if activeUtility !== "none"}
      <div class={`nk-utility-overlay is-${activeUtility}`}>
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
            <section class="nk-popover nk-overlay-panel liquid-glass-menu nk-materialize" aria-label={t("app.tools.search")} data-testid="panel-search">
              <div class="nk-overlay-loading">
                <span class="nk-pulse-dot" aria-hidden="true"></span>
                <p class="nk-muted" style="margin: 0;">{t("search.state.loading")}</p>
              </div>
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
            <section class="nk-popover nk-overlay-panel liquid-glass-menu nk-materialize" aria-label={t("app.tools.quick_create")} data-testid="panel-quick-create">
              <div class="nk-overlay-loading">
                <span class="nk-pulse-dot" aria-hidden="true"></span>
                <p class="nk-muted" style="margin: 0;">{t("system.status.loading")}</p>
              </div>
            </section>
          {/if}
        {:else if activeUtility === "notifications"}
          <section class="nk-popover nk-overlay-panel nk-notif-panel liquid-glass-menu nk-materialize" aria-label={t("notif.drawer.title")} data-testid="panel-notifications">
            <div class="nk-overlay-head">
              <div class="nk-overlay-title-wrap">
                <Icon name="bell" size={16} />
                <strong>{t("notif.drawer.title")}</strong>
                {#if notifInbox.unread_count > 0}
                  <span class="liquid-glass-chip nk-notif-count-chip">{notifInbox.unread_count}</span>
                {/if}
              </div>
              <div class="nk-overlay-head-actions">
                {#if notifInbox.unread_count > 0}
                  <button type="button" class="nk-button nk-compact-btn" data-testid="notif-mark-all-btn" onclick={() => void markAllNotifsRead()}>
                    {t("notif.drawer.mark_all")}
                  </button>
                {/if}
                <button
                  type="button"
                  class="nk-overlay-close-btn"
                  aria-label={t("app.tools.close")}
                  title={t("app.tools.close")}
                  onclick={() => (activeUtility = "none")}
                >
                  <Icon name="close" size={16} />
                </button>
              </div>
            </div>

            <div class="nk-notif-toggles">
              <label class="nk-notif-toggle">
                <input
                  type="checkbox"
                  checked={notifInbox.prefs.muted}
                  data-testid="notif-mute-toggle"
                  onchange={(e) => void updateNotifPrefs((e.currentTarget as HTMLInputElement).checked, notifInbox.prefs.email_enabled)}
                />
                <span>{t("notif.drawer.muted")}</span>
              </label>
              <label class="nk-notif-toggle">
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
              <div class="nk-notif-empty">
                <Icon name="bell" size={22} />
                <p class="nk-muted" style="margin: 0;">{t("notif.drawer.empty")}</p>
              </div>
            {:else}
              <ul class="nk-list nk-notif-list" data-testid="notif-list">
                {#each notifInbox.notifications as n (n.notif_uid)}
                  <li class={`nk-list-item nk-notif-row ${n.read ? "is-read" : "is-unread"}`} data-testid={`notif-row-${n.notif_uid}`}>
                    <div class="nk-notif-row-body">
                      <div class="nk-notif-row-top">
                        <span class="liquid-glass-chip nk-notif-kind-chip">{t(`notif.kind.${n.kind}`)}</span>
                        {#if n.aggregate_count > 1}
                          <span class="nk-muted nk-notif-agg">×{n.aggregate_count}</span>
                        {/if}
                      </div>
                      <strong class="nk-notif-row-title">{n.title}</strong>
                    </div>
                    <div class="nk-notif-row-actions">
                      {#if n.kind === "ai_pending_approval"}
                        <button
                          type="button"
                          class="nk-button nk-compact-btn"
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
                        <button type="button" class="nk-button nk-compact-btn" data-testid={`notif-read-${n.notif_uid}`} onclick={() => void markNotifRead(n.notif_uid)}>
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
          <section class="nk-popover nk-overlay-panel nk-avatar-panel liquid-glass-menu nk-materialize" aria-label={t("app.tools.avatar_menu")} data-testid="panel-avatar">
            <div class="nk-avatar-profile">
              <span class="nk-avatar-lg" style={`background: ${prefs.avatar_color}; color: ${avatarInk};`} aria-hidden="true">
                {initials}
              </span>
              <div class="nk-avatar-profile-meta">
                <p class="nk-avatar-banner" data-testid="signed-in-banner">
                  {t("auth.account.signed_in_as", { username: user.username, role: user.team_role })}
                </p>
              </div>
            </div>

            <div class="nk-menu-section">
              <span class="nk-menu-section-label">{t("app.tools.default_home_label")}</span>
              <div class="nk-menu-pills">
                <button
                  type="button"
                  class={`nk-menu-pill ${prefs.default_home === "projects" ? "is-active" : ""}`}
                  aria-pressed={prefs.default_home === "projects"}
                  data-testid="default-home-projects"
                  onclick={() => void setDefaultHome("projects")}
                >
                  {t("app.tools.default_home_projects")}
                </button>
                <button
                  type="button"
                  class={`nk-menu-pill ${prefs.default_home === "mine" ? "is-active" : ""}`}
                  aria-pressed={prefs.default_home === "mine"}
                  data-testid="default-home-mine"
                  onclick={() => void setDefaultHome("mine")}
                >
                  {t("app.tools.default_home_mine")}
                </button>
              </div>
            </div>

            <div class="nk-menu-section">
              <span class="nk-menu-section-label">{t("app.locale.label")}</span>
              <div class="nk-menu-pills" role="group" aria-label={t("app.locale.label")}>
                {#each SUPPORTED_LOCALES as loc (loc)}
                  <button
                    type="button"
                    class={`nk-menu-pill ${locale === loc ? "is-active" : ""}`}
                    aria-pressed={locale === loc}
                    onclick={() => void onSelectLocale(loc)}
                  >
                    {loc === "zh-CN" ? "简体中文" : "English"}
                  </button>
                {/each}
              </div>
            </div>

            <div class="nk-menu-section nk-menu-list">
              <button
                type="button"
                class="nk-menu-item"
                data-testid="open-settings-btn"
                onclick={() => {
                  activeUtility = "none";
                  onNavigate("/settings/profile");
                }}
              >
                <Icon name="settings" size={15} />
                <span>{t("settings.nav.title")}</span>
              </button>

              {#if user.team_role === "root_admin"}
                {#each adminSettingsLinks as item (item.id)}
                  <button
                    type="button"
                    class="nk-menu-item"
                    data-testid={item.testId}
                    onclick={() => {
                      activeUtility = "none";
                      onNavigate(item.path);
                    }}
                  >
                    <Icon name={item.icon} size={15} />
                    <span>{t(item.labelKey)}</span>
                  </button>
                {/each}
              {/if}

              <button
                type="button"
                class="nk-menu-item"
                data-testid="open-account-btn"
                onclick={() => {
                  activeUtility = "none";
                  onNavigate("/account");
                }}
              >
                <Icon name="user" size={15} />
                <span>{t("app.tools.open_account")}</span>
              </button>
            </div>

            <div class="nk-menu-footer">
              <button type="button" class="nk-menu-item nk-menu-item-danger" data-testid="logout-single" onclick={() => void onLogout(false)}>
                <Icon name="logout" size={15} />
                <span>{t("auth.account.logout")}</span>
              </button>
            </div>
          </section>
        {/if}
      </div>
    {/if}
  </div>

  <nav
    aria-label={t("app.nav.breadcrumbs")}
    class={`nk-breadcrumbs nk-crumb-bar ${breadcrumbs.length <= 1 && !returnSearchAvailable ? "is-subtle" : "liquid-glass-chip is-deep"}`}
    data-testid="breadcrumbs"
  >
    {#if returnSearchAvailable}
      <button
        type="button"
        class="nk-button nk-crumb-return"
        data-testid="return-to-search"
        onclick={handleReturnToSearch}
      >
        <Icon name="arrow-left" size={14} />
        <span>{t("search.action.return_to_results")}</span>
      </button>
    {/if}
    {#each breadcrumbs as crumb, idx (`${idx}:${crumb.path}`)}
      {#if idx > 0}
        <span class="nk-crumb-sep" aria-hidden="true">
          <Icon name="chevron-right" size={14} />
        </span>
      {/if}
      <a
        href={crumb.path}
        class="nk-crumb-link"
        aria-current={idx === breadcrumbs.length - 1 ? "page" : undefined}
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
      {#key viewKey}
        <div
          class="nk-route-stage"
          in:fade={{ duration: reducedMotion ? 0 : 180 }}
        >
          {#if activeSection === "admin" && detailViewState === "forbidden"}
            <section class="nk-card liquid-glass" use:liquidGlass data-testid="forbidden-view">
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
            <section class="nk-card liquid-glass" use:liquidGlass data-testid="section-progress">
              <h1>{t("app.page.progress_title")}</h1>
              <ProgressComp {t} {onNavigate} />
            </section>
          {:else if activeSection === "activity" && !routePath.includes("/detail/") && ActivityComp}
            <section class="nk-card liquid-glass" use:liquidGlass data-testid="section-activity">
              <h1>{t("app.page.activity_title")}</h1>
              <ActivityComp {t} isRootAdmin={user.team_role === "root_admin"} {onNavigate} />
            </section>
          {:else if activeSection === "mine" && !routePath.includes("/detail/") && MineComp}
            <section class="nk-card liquid-glass" use:liquidGlass data-testid="section-mine">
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
                <button type="submit" class="nk-button nk-button-primary liquid-glass-primary" data-testid="save-pref-btn">
                  {t("ui.state.save_pref_btn")}
                </button>
              </form>
            </section>
          {:else if activeSection === "account"}
            <AccountSecurityPanel {t} {status} {user} {onLogout} {onRefreshStatus} />
          {:else if routePath.includes("/detail/")}
            <section class="nk-card liquid-glass" use:liquidGlass data-testid="deep-detail-view">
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
            <section class="nk-card liquid-glass" use:liquidGlass data-testid={`section-${activeSection}`}>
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
                  <button type="submit" class="nk-button nk-button-primary liquid-glass-primary" data-testid="save-pref-btn">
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
        </div>
      {/key}
    </main>

    {#if aiOpen}
      <div
        class="nk-ai-slot"
        in:fly={{ x: reducedMotion ? 0 : 20, duration: reducedMotion ? 0 : 260, easing: cubicOut }}
        out:fly={{ x: reducedMotion ? 0 : 18, duration: reducedMotion ? 0 : 180 }}
      >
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
          <aside class="nk-ai-panel liquid-glass nk-materialize" use:liquidGlass aria-label={t("ai.sidebar.title")} data-testid="ai-sidebar">
            <div class="nk-overlay-head">
              <div class="nk-overlay-title-wrap">
                <Icon name="sparkles" size={16} />
                <strong style="white-space: nowrap;">{t("ai.sidebar.title")}</strong>
              </div>
              <button
                type="button"
                class="nk-overlay-close-btn"
                data-testid="ai-close-btn"
                aria-label={t("ai.sidebar.close")}
                onclick={() => void closeAi()}
              >
                <Icon name="close" size={16} />
              </button>
            </div>
            {#if aiInitialPlanUid}
              <section
                class="nk-plan-drawer"
                aria-label={t("ai.plan.title")}
                data-testid="ai-change-plan-drawer"
              >
                <div class="nk-overlay-loading">
                  <span class="nk-pulse-dot" aria-hidden="true"></span>
                  <p class="nk-muted" style="margin: 0;">{t("system.status.loading")}</p>
                </div>
              </section>
            {:else}
              <div class="nk-overlay-loading">
                <span class="nk-pulse-dot" aria-hidden="true"></span>
                <p class="nk-muted" style="margin: 0;">{t("system.status.loading")}</p>
              </div>
            {/if}
          </aside>
        {/if}
      </div>
    {/if}
  </div>
</div>

<style>
  .nk-app-shell {
    min-height: 100vh;
  }

  .nk-topbar-sticky {
    position: sticky;
    top: 0.75rem;
    z-index: 40;
    margin-bottom: 1rem;
  }

  .nk-pill-header {
    display: flex;
    flex-wrap: nowrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    padding: 0.45rem 0.55rem 0.45rem 0.85rem;
    border-radius: 9999px;
    margin-bottom: 0;
  }

  .nk-header-brand {
    flex-shrink: 0;
  }

  .nk-brand-link {
    display: inline-flex;
    align-items: center;
    gap: 0.55rem;
    text-decoration: none;
    color: var(--nk-text);
  }

  .nk-brand-wordmark {
    font-size: 1rem;
    font-weight: 700;
    letter-spacing: -0.025em;
    white-space: nowrap;
  }

  .nk-primary-nav {
    display: flex;
    align-items: center;
    min-width: 0;
  }

  .nk-pill-nav {
    position: relative;
    display: inline-flex;
    flex-wrap: nowrap;
    align-items: center;
    gap: 0.15rem;
    padding: 0.22rem;
    border-radius: 9999px;
    background: var(--nk-surface-subtle);
    isolation: isolate;
  }

  .nk-nav-indicator {
    position: absolute;
    top: 0;
    left: 0;
    border-radius: 9999px;
    background: var(--nk-accent);
    box-shadow:
      inset 0 1px 0 rgba(255, 255, 255, 0.42),
      0 4px 14px rgba(56, 189, 248, 0.26);
    pointer-events: none;
    z-index: 0;
    transition:
      transform 340ms var(--ease-spring),
      width 340ms var(--ease-spring),
      height 340ms var(--ease-spring),
      opacity 180ms ease;
  }

  .nk-pill-nav-item {
    display: flex;
  }

  .nk-pill-nav-link {
    position: relative;
    z-index: 1;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 0.38rem;
    padding: 0.42rem 0.85rem;
    border-radius: 9999px;
    text-decoration: none;
    color: var(--nk-text-muted);
    font-size: 0.89rem;
    font-weight: 500;
    white-space: nowrap;
    transition: color 180ms ease, background 180ms ease, transform 100ms ease-out;
  }

  .nk-pill-nav-link:hover {
    color: var(--nk-text);
    background: var(--nk-surface-hover);
  }

  .nk-pill-nav-link:active {
    transform: scale(0.96);
  }

  .nk-pill-nav.has-indicator .nk-pill-nav-link[aria-current="page"] {
    background: transparent;
    color: var(--nk-accent-text);
    font-weight: 600;
  }

  .nk-pill-nav.has-indicator .nk-pill-nav-link[aria-current="page"]:hover {
    background: transparent;
  }

  .nk-pill-nav-link :global(.nk-nav-icon) {
    flex-shrink: 0;
    opacity: 0.92;
  }

  .nk-utility-bar {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    flex-shrink: 0;
  }

  .nk-tool-btn {
    font: inherit;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 0.38rem;
    height: 2.2rem;
    padding: 0 0.72rem;
    border: none;
    border-radius: 9999px;
    background: transparent;
    color: var(--nk-text);
    font-size: 0.84rem;
    font-weight: 500;
    white-space: nowrap;
    cursor: pointer;
    transition: background 160ms ease, color 160ms ease, transform 100ms ease-out, box-shadow 180ms ease;
  }

  .nk-tool-btn:hover {
    background: var(--nk-surface-hover);
  }

  .nk-tool-btn:active {
    transform: scale(0.95);
  }

  .nk-tool-btn.is-active:not(.liquid-glass-ai) {
    background: var(--nk-accent-soft);
    color: var(--nk-accent);
  }

  .nk-tool-icon-btn {
    width: 2.2rem;
    padding: 0;
  }

  .nk-tool-search {
    background: var(--nk-surface-subtle);
    padding: 0 0.55rem 0 0.75rem;
  }

  .nk-tool-kbd {
    font-family: var(--nk-font-mono);
    font-size: 0.68rem;
    font-weight: 600;
    padding: 0.1rem 0.38rem;
    border-radius: 0.42rem;
    color: var(--nk-text-muted);
    line-height: 1.25;
  }

  .nk-tool-ai {
    padding: 0 0.8rem;
    font-weight: 600;
  }

  .nk-tool-ai:not(.liquid-glass-ai) {
    background: var(--nk-surface-subtle);
  }

  .nk-tool-ai.liquid-glass-ai.is-active {
    background: var(--glass-ai-bg);
    color: var(--glass-ai-fg, #f8fafc);
    border: 1px solid var(--glass-ai-border);
    box-shadow: var(--glass-ai-shadow);
  }

  .nk-tool-ai.liquid-glass-ai.is-active:hover {
    background: var(--glass-ai-bg-hover);
  }

  .nk-notif-btn {
    position: relative;
  }

  .nk-notif-badge {
    position: absolute;
    top: -0.1rem;
    right: -0.14rem;
    min-width: 1rem;
    height: 1rem;
    padding: 0 0.26rem;
    border-radius: 9999px;
    background: var(--nk-danger-solid, #b91c1c);
    color: var(--nk-danger-solid-text, #ffffff);
    font-size: 0.64rem;
    font-weight: 700;
    line-height: 1rem;
    text-align: center;
    font-variant-numeric: tabular-nums;
    pointer-events: none;
    box-shadow: 0 0 0 2px var(--nk-bg);
    animation: nk-badge-pop 280ms var(--ease-bounce);
  }

  @keyframes nk-badge-pop {
    from {
      transform: scale(0.5);
      opacity: 0;
    }
    to {
      transform: scale(1);
      opacity: 1;
    }
  }

  .nk-shell-avatar {
    position: relative;
    min-width: 2.2rem;
    height: 2.2rem;
    padding: 0;
    border: 2px solid rgba(255, 255, 255, 0.55);
    box-shadow:
      0 0 0 1px rgba(56, 189, 248, 0.35),
      0 3px 10px rgba(0, 0, 0, 0.25);
  }

  .nk-shell-avatar.is-active {
    box-shadow:
      0 0 0 2px var(--nk-accent),
      0 4px 16px rgba(56, 189, 248, 0.35);
  }

  .nk-avatar-online-dot {
    position: absolute;
    right: -1px;
    bottom: -1px;
    width: 0.58rem;
    height: 0.58rem;
    border-radius: 9999px;
    background: #22c55e;
    box-shadow: 0 0 0 2px var(--nk-bg);
  }

  /* Floating anchored overlays */
  .nk-utility-overlay {
    position: absolute;
    top: calc(100% + 0.6rem);
    right: 0;
    z-index: 45;
    width: min(94vw, 28rem);
    max-width: 100%;
  }

  .nk-utility-overlay.is-search {
    width: min(94vw, 42.5rem);
  }

  .nk-utility-overlay.is-quick_create {
    width: min(94vw, 29rem);
  }

  .nk-utility-overlay.is-notifications {
    width: min(94vw, 26rem);
  }

  .nk-utility-overlay.is-avatar {
    width: min(94vw, 21rem);
  }

  .nk-overlay-panel {
    width: 100%;
    padding: 0.95rem 1.05rem;
    border-radius: 1.25rem;
    margin-bottom: 0;
  }

  .nk-overlay-loading {
    display: flex;
    align-items: center;
    gap: 0.55rem;
    padding: 0.5rem 0.25rem;
  }

  .nk-overlay-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.6rem;
    padding-bottom: 0.65rem;
    margin-bottom: 0.65rem;
    border-bottom: 1px solid var(--nk-divider);
  }

  .nk-overlay-title-wrap {
    display: inline-flex;
    align-items: center;
    gap: 0.45rem;
    min-width: 0;
  }

  .nk-overlay-head-actions {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    flex-shrink: 0;
  }

  .nk-compact-btn {
    font-size: 0.78rem;
    padding: 0.28rem 0.6rem;
    border-radius: 9999px;
  }

  .nk-overlay-close-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 1.9rem;
    height: 1.9rem;
    border: none;
    border-radius: 9999px;
    background: transparent;
    color: var(--nk-text-muted);
    cursor: pointer;
    transition: background 150ms ease, color 150ms ease, transform 100ms ease-out;
  }

  .nk-overlay-close-btn:hover {
    background: var(--nk-surface-hover);
    color: var(--nk-text);
  }

  .nk-notif-count-chip {
    font-size: 0.72rem;
    font-weight: 700;
    padding: 0.08rem 0.45rem;
    border-radius: 9999px;
    font-variant-numeric: tabular-nums;
  }

  .nk-notif-toggles {
    display: flex;
    flex-wrap: wrap;
    gap: 0.9rem;
    padding-bottom: 0.65rem;
    margin-bottom: 0.5rem;
    border-bottom: 1px solid var(--nk-divider);
    font-size: 0.84rem;
  }

  .nk-notif-toggle {
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
    cursor: pointer;
    color: var(--nk-text-muted);
  }

  .nk-notif-empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 0.5rem;
    padding: 1.4rem 0.5rem;
    color: var(--nk-text-muted);
    text-align: center;
  }

  .nk-notif-list {
    max-height: 21rem;
    overflow-y: auto;
    gap: 0;
  }

  .nk-notif-row {
    padding: 0.65rem 0.35rem;
    border-radius: 0.65rem;
    flex-direction: column;
    align-items: stretch;
    gap: 0.45rem;
  }

  .nk-notif-row.is-unread {
    background: var(--nk-accent-soft);
  }

  .nk-notif-row-body {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
  }

  .nk-notif-row-top {
    display: flex;
    align-items: center;
    gap: 0.45rem;
  }

  .nk-notif-kind-chip {
    font-size: 0.72rem;
    font-weight: 600;
    padding: 0.1rem 0.45rem;
    border-radius: 9999px;
  }

  .nk-notif-agg {
    font-size: 0.76rem;
    font-variant-numeric: tabular-nums;
  }

  .nk-notif-row-title {
    font-size: 0.88rem;
  }

  .nk-notif-row-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
  }

  /* Avatar menu */
  .nk-avatar-profile {
    display: flex;
    align-items: center;
    gap: 0.7rem;
    padding-bottom: 0.75rem;
    margin-bottom: 0.65rem;
    border-bottom: 1px solid var(--nk-divider);
  }

  .nk-avatar-lg {
    width: 2.5rem;
    height: 2.5rem;
    border-radius: 9999px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: #ffffff;
    font-weight: 700;
    font-size: 0.94rem;
    flex-shrink: 0;
    border: 2px solid rgba(255, 255, 255, 0.45);
  }

  .nk-avatar-profile-meta {
    min-width: 0;
  }

  .nk-avatar-banner {
    margin: 0;
    font-size: 0.86rem;
    font-weight: 600;
    line-height: 1.35;
    word-break: break-word;
  }

  .nk-menu-section {
    padding: 0.45rem 0;
    border-bottom: 1px solid var(--nk-divider);
  }

  .nk-menu-section-label {
    display: block;
    font-size: 0.74rem;
    font-weight: 600;
    color: var(--nk-text-muted);
    margin-bottom: 0.4rem;
    padding: 0 0.25rem;
  }

  .nk-menu-pills {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 0.3rem;
    padding: 0.2rem;
    border-radius: 0.75rem;
    background: var(--nk-surface-subtle);
  }

  .nk-menu-pill {
    font: inherit;
    font-size: 0.8rem;
    font-weight: 600;
    padding: 0.38rem 0.5rem;
    border: none;
    border-radius: 0.58rem;
    background: transparent;
    color: var(--nk-text-muted);
    cursor: pointer;
    transition: background 150ms ease, color 150ms ease;
  }

  .nk-menu-pill:hover {
    color: var(--nk-text);
  }

  .nk-menu-pill.is-active {
    background: var(--nk-accent);
    color: var(--nk-accent-text);
  }

  .nk-menu-list {
    display: flex;
    flex-direction: column;
    gap: 0.1rem;
  }

  .nk-menu-item {
    font: inherit;
    width: 100%;
    display: flex;
    align-items: center;
    gap: 0.55rem;
    padding: 0.48rem 0.55rem;
    border: none;
    border-radius: 0.65rem;
    background: transparent;
    color: var(--nk-text);
    font-size: 0.87rem;
    font-weight: 500;
    text-align: left;
    cursor: pointer;
    transition: background 140ms ease, transform 90ms ease-out;
  }

  .nk-menu-item:hover {
    background: var(--nk-surface-hover);
  }

  .nk-menu-item:active {
    transform: scale(0.985);
  }

  .nk-menu-footer {
    padding-top: 0.45rem;
  }

  .nk-menu-item-danger {
    color: var(--nk-danger);
  }

  .nk-menu-item-danger:hover {
    background: var(--nk-danger-bg);
  }

  /* Breadcrumbs */
  .nk-crumb-bar {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.25rem;
    margin-bottom: 0.85rem;
    font-size: 0.84rem;
    color: var(--nk-text-muted);
    max-width: 100%;
  }

  .nk-crumb-bar.is-subtle {
    opacity: 0.72;
    padding: 0 0.25rem;
  }

  .nk-crumb-bar.is-deep {
    padding: 0.3rem 0.72rem;
    border-radius: 9999px;
  }

  .nk-crumb-return {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    padding: 0.22rem 0.58rem;
    border-radius: 9999px;
    font-size: 0.8rem;
    margin-right: 0.35rem;
  }

  .nk-crumb-sep {
    display: inline-flex;
    opacity: 0.6;
  }

  .nk-crumb-link {
    text-decoration: none;
    color: var(--nk-text-muted);
    font-weight: 500;
    padding: 0.08rem 0.2rem;
    border-radius: 0.35rem;
    transition: color 140ms ease;
  }

  .nk-crumb-link:hover {
    color: var(--nk-text);
  }

  .nk-crumb-link[aria-current="page"] {
    color: var(--nk-text);
    font-weight: 600;
  }

  .nk-route-stage {
    min-width: 0;
  }

  .nk-ai-slot {
    min-width: 0;
  }

  /* Responsive */
  @media (max-width: 1080px) {
    .nk-tool-kbd,
    .nk-tool-text {
      display: none;
    }

    .nk-tool-search {
      width: 2.2rem;
      padding: 0;
    }
  }

  @media (max-width: 900px) {
    .nk-tool-text-ai {
      display: none;
    }

    .nk-tool-ai {
      width: 2.2rem;
      padding: 0;
    }
  }

  @media (max-width: 768px) {
    .nk-topbar-sticky {
      top: 0.5rem;
      margin-bottom: 0.75rem;
    }

    .nk-pill-header {
      flex-wrap: wrap;
      border-radius: 1.25rem;
      padding: 0.5rem 0.6rem;
      gap: 0.45rem;
    }

    .nk-brand-wordmark {
      font-size: 0.94rem;
    }

    .nk-primary-nav {
      order: 3;
      width: 100%;
    }

    .nk-pill-nav {
      width: 100%;
      display: grid;
      grid-template-columns: repeat(4, minmax(0, 1fr));
      gap: 0.15rem;
    }

    .nk-pill-nav-link {
      padding: 0.4rem 0.25rem;
      font-size: 0.8rem;
      gap: 0.25rem;
      width: 100%;
    }

    .nk-utility-bar {
      gap: 0.2rem;
      margin-left: auto;
    }

    .nk-tool-btn,
    .nk-tool-icon-btn,
    .nk-tool-search,
    .nk-tool-ai {
      width: 2rem;
      height: 2rem;
    }

    .nk-shell-avatar {
      min-width: 2rem;
      height: 2rem;
      font-size: 0.76rem;
    }

    .nk-notif-btn {
      margin-right: 0.14rem;
    }

    .nk-notif-badge {
      top: -0.22rem;
      right: -0.22rem;
      min-width: 0.92rem;
      height: 0.92rem;
      padding: 0 0.2rem;
      font-size: 0.58rem;
      line-height: 0.92rem;
      box-shadow: 0 0 0 1.5px var(--nk-bg);
    }

    .nk-avatar-online-dot {
      right: -2px;
      bottom: -2px;
      width: 0.48rem;
      height: 0.48rem;
      box-shadow: 0 0 0 1.5px var(--nk-bg);
    }

    .nk-utility-overlay,
    .nk-utility-overlay.is-search,
    .nk-utility-overlay.is-quick_create,
    .nk-utility-overlay.is-notifications,
    .nk-utility-overlay.is-avatar {
      left: 0;
      right: 0;
      width: 100%;
    }
  }

  @media (max-width: 380px) {
    .nk-brand-wordmark {
      display: none;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .nk-nav-indicator,
    .nk-pill-nav-link,
    .nk-tool-btn,
    .nk-notif-badge {
      transition-duration: 0.01ms !important;
      animation-duration: 0.01ms !important;
    }
  }
</style>

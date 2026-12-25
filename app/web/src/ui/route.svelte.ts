// Reactive browser router & canonical deep-link utilities (Svelte 5 Runes).
// Synchronizes pathname and searchParams across pushState, replaceState, and popstate.

export interface ParsedRouteTarget {
  pathname: string;
  search: string;
}

export function parseRouteTarget(raw: string, basePathname = "/"): ParsedRouteTarget {
  const hashIdx = raw.indexOf("#");
  const withoutHash = hashIdx >= 0 ? raw.slice(0, hashIdx) : raw;
  const qIdx = withoutHash.indexOf("?");
  let rawPath = qIdx >= 0 ? withoutHash.slice(0, qIdx) : withoutHash;
  const rawSearch = qIdx >= 0 ? withoutHash.slice(qIdx) : "";
  if (!rawPath) {
    rawPath = basePathname || "/";
  } else if (!rawPath.startsWith("/")) {
    rawPath = `/${rawPath}`;
  }
  const search = rawSearch === "?" ? "" : rawSearch;
  return { pathname: rawPath, search };
}

class ReactiveRouteStore {
  pathname = $state(typeof window !== "undefined" ? window.location.pathname : "/");
  search = $state(typeof window !== "undefined" ? window.location.search : "");
  readonly searchParams = $derived(new URLSearchParams(this.search));
  readonly href = $derived(`${this.pathname}${this.search}`);

  syncFromLocation(): void {
    if (typeof window === "undefined") return;
    const nextPath = window.location.pathname || "/";
    const nextSearch = window.location.search || "";
    if (this.pathname !== nextPath) this.pathname = nextPath;
    if (this.search !== nextSearch) this.search = nextSearch;
  }

  applyRaw(raw: string): void {
    const parsed = parseRouteTarget(raw, this.pathname);
    if (this.pathname !== parsed.pathname) this.pathname = parsed.pathname;
    if (this.search !== parsed.search) this.search = parsed.search;
  }
}

export const appRoute = new ReactiveRouteStore();

let listenerRefs = 0;
let restoreHistoryPatch: (() => void) | null = null;

export function initRouteListener(): () => void {
  if (typeof window === "undefined") {
    return () => {};
  }
  appRoute.syncFromLocation();
  listenerRefs += 1;

  if (listenerRefs === 1) {
    const onPopState = () => {
      appRoute.syncFromLocation();
    };
    window.addEventListener("popstate", onPopState);

    const origPushState = window.history.pushState.bind(window.history);
    const origReplaceState = window.history.replaceState.bind(window.history);

    window.history.pushState = (
      data: unknown,
      unused: string,
      url?: string | URL | null,
    ): void => {
      origPushState(data, unused, url);
      appRoute.syncFromLocation();
    };

    window.history.replaceState = (
      data: unknown,
      unused: string,
      url?: string | URL | null,
    ): void => {
      origReplaceState(data, unused, url);
      appRoute.syncFromLocation();
    };

    restoreHistoryPatch = () => {
      window.removeEventListener("popstate", onPopState);
      window.history.pushState = origPushState;
      window.history.replaceState = origReplaceState;
    };
  }

  let cleaned = false;
  return () => {
    if (cleaned) return;
    cleaned = true;
    listenerRefs = Math.max(0, listenerRefs - 1);
    if (listenerRefs === 0 && restoreHistoryPatch) {
      restoreHistoryPatch();
      restoreHistoryPatch = null;
    }
  };
}

export function navigate(
  path: string,
  state: Record<string, unknown> = {},
  replace = false,
): void {
  const base = typeof window !== "undefined" ? window.location.pathname : appRoute.pathname;
  const parsed = parseRouteTarget(path, base);
  const full = `${parsed.pathname}${parsed.search}`;

  if (typeof window !== "undefined") {
    const current = `${window.location.pathname}${window.location.search}`;
    if (replace) {
      window.history.replaceState(state, "", full);
    } else if (current !== full) {
      window.history.pushState(state, "", full);
    }
  }
  if (appRoute.pathname !== parsed.pathname) {
    appRoute.pathname = parsed.pathname;
  }
  if (appRoute.search !== parsed.search) {
    appRoute.search = parsed.search;
  }
}

const PRESERVED_AUTH_PREFIXES = [
  "/mine",
  "/progress",
  "/activity",
  "/settings",
  "/account",
  "/projects",
  "/admin",
  "/oauth/authorize",
] as const;

/**
 * Returns true when `pathname` is an authenticated application deep-link that
 * should be preserved across login rather than reset to "/".
 */
export function isPreservableAuthenticatedRoute(
  pathname: string,
  teamRole?: string | null,
): boolean {
  if (
    teamRole &&
    teamRole !== "root_admin" &&
    pathname.startsWith("/settings/") &&
    pathname !== "/settings/profile" &&
    pathname !== "/settings/security"
  ) {
    return false;
  }
  for (const prefix of PRESERVED_AUTH_PREFIXES) {
    if (pathname === prefix || pathname.startsWith(`${prefix}/`)) {
      return true;
    }
  }
  return false;
}

/**
 * Clears localStorage and sessionStorage entries scoped ONLY to `userUid`,
 * never deleting another account's `nookrel:draft:<otherUser>:*` drafts.
 */
export function clearAccountScopedStorageForUser(
  local: Pick<Storage, "length" | "key" | "removeItem"> | null | undefined,
  session: Pick<Storage, "clear"> | null | undefined,
  userUid: string | null | undefined,
): void {
  if (local && userUid) {
    try {
      const encoded = encodeURIComponent(userUid);
      const draftPrefixV0 = `nookrel:draft:${encoded}:`;
      const draftPrefixV1 = `nookrel:draft:v1:${encoded}:`;
      const viewModeExact = `nookrel.projects.viewMode.${userUid}`;
      const viewModeEncoded = `nookrel.projects.viewMode.${encoded}`;
      const toRemove: string[] = [];
      for (let i = 0; i < local.length; i += 1) {
        const key = local.key(i);
        if (!key) continue;
        if (key.startsWith("nookrel:draft:")) {
          if (key.startsWith(draftPrefixV0) || key.startsWith(draftPrefixV1)) {
            toRemove.push(key);
          }
          continue;
        }
        if (
          key === viewModeExact ||
          key === viewModeEncoded ||
          key.endsWith(`:${encoded}`) ||
          key.includes(`.${encoded}.`)
        ) {
          toRemove.push(key);
        }
      }
      for (const key of toRemove) {
        local.removeItem(key);
      }
    } catch {
      // Ignore storage cleanup errors in restricted browsers.
    }
  }
  try {
    session?.clear();
  } catch {
    // Ignore sessionStorage cleanup errors.
  }
}

export type ProjectSubTab =
  | "home"
  | "tasks"
  | "docs"
  | "tables"
  | "files"
  | "progress"
  | "activity";

export interface ParsedProjectSubRoute {
  subTab: ProjectSubTab;
  docUid: string | null;
  tableUid: string | null;
  recordUid: string | null;
  workbookUid: string | null;
  taskUid: string | null;
  fileUid: string | null;
}

function safeDecodeSegment(seg: string | undefined): string | null {
  if (!seg) return null;
  try {
    const decoded = decodeURIComponent(seg).trim();
    return decoded.length > 0 ? decoded : null;
  } catch {
    return seg.trim() || null;
  }
}

export function parseProjectSubRoute(
  projectUid: string,
  routePath: string,
  routeSearch = "",
): ParsedProjectSubRoute {
  const encodedPrefix = `/projects/${encodeURIComponent(projectUid)}`;
  const rawPrefix = `/projects/${projectUid}`;
  let rest = "";
  if (routePath.startsWith(encodedPrefix)) {
    rest = routePath.slice(encodedPrefix.length);
  } else if (routePath.startsWith(rawPrefix)) {
    rest = routePath.slice(rawPrefix.length);
  }

  const params = new URLSearchParams(routeSearch);
  const queryRecord = params.get("record")?.trim() || null;
  const queryWorkbook = params.get("workbook")?.trim() || null;
  const queryFile = params.get("file")?.trim() || null;

  if (rest === "/tasks" || rest.startsWith("/tasks/")) {
    const m = /^\/tasks(?:\/([^/]+))?\/?$/.exec(rest);
    return {
      subTab: "tasks",
      docUid: null,
      tableUid: null,
      recordUid: null,
      workbookUid: null,
      taskUid: safeDecodeSegment(m?.[1]),
      fileUid: null,
    };
  }

  if (rest === "/docs" || rest.startsWith("/docs/")) {
    const m = /^\/docs(?:\/([^/]+))?\/?$/.exec(rest);
    return {
      subTab: "docs",
      docUid: safeDecodeSegment(m?.[1]),
      tableUid: null,
      recordUid: null,
      workbookUid: null,
      taskUid: null,
      fileUid: null,
    };
  }

  if (rest === "/workbooks" || rest.startsWith("/workbooks/")) {
    const m = /^\/workbooks(?:\/([^/]+))?\/?$/.exec(rest);
    return {
      subTab: "tables",
      docUid: null,
      tableUid: null,
      recordUid: null,
      workbookUid: safeDecodeSegment(m?.[1]) ?? queryWorkbook,
      taskUid: null,
      fileUid: null,
    };
  }

  if (rest === "/tables" || rest.startsWith("/tables/")) {
    const recMatch = /^\/tables\/([^/]+)\/records\/([^/]+)\/?$/.exec(rest);
    if (recMatch) {
      return {
        subTab: "tables",
        docUid: null,
        tableUid: safeDecodeSegment(recMatch[1]),
        recordUid: safeDecodeSegment(recMatch[2]),
        workbookUid: null,
        taskUid: null,
        fileUid: null,
      };
    }
    const tblMatch = /^\/tables(?:\/([^/]+))?\/?$/.exec(rest);
    const pathTableUid = safeDecodeSegment(tblMatch?.[1]);
    return {
      subTab: "tables",
      docUid: null,
      tableUid: pathTableUid,
      recordUid: queryRecord,
      workbookUid: queryWorkbook,
      taskUid: null,
      fileUid: null,
    };
  }

  if (rest === "/files" || rest.startsWith("/files/")) {
    const m = /^\/files(?:\/([^/]+))?\/?$/.exec(rest);
    return {
      subTab: "files",
      docUid: null,
      tableUid: null,
      recordUid: null,
      workbookUid: null,
      taskUid: null,
      fileUid: safeDecodeSegment(m?.[1]) ?? queryFile,
    };
  }

  if (rest === "/progress" || rest.startsWith("/progress/")) {
    return {
      subTab: "progress",
      docUid: null,
      tableUid: null,
      recordUid: null,
      workbookUid: null,
      taskUid: null,
      fileUid: null,
    };
  }

  if (rest === "/activity" || rest.startsWith("/activity/")) {
    return {
      subTab: "activity",
      docUid: null,
      tableUid: null,
      recordUid: null,
      workbookUid: null,
      taskUid: null,
      fileUid: null,
    };
  }

  return {
    subTab: "home",
    docUid: null,
    tableUid: null,
    recordUid: null,
    workbookUid: null,
    taskUid: null,
    fileUid: null,
  };
}

export interface SearchHitLinkTarget {
  resource_type: string;
  resource_uid: string;
  parent_uid: string;
  project_uid: string;
  title?: string;
}

export function buildSearchHitPath(hit: SearchHitLinkTarget): string {
  if (hit.resource_type === "project") {
    const targetPuid = hit.project_uid || hit.resource_uid;
    return targetPuid ? `/projects/${encodeURIComponent(targetPuid)}` : "/projects";
  }

  const puid = encodeURIComponent(hit.project_uid);
  const ruid = encodeURIComponent(hit.resource_uid);

  switch (hit.resource_type) {
    case "task":
      return hit.resource_uid ? `/projects/${puid}/tasks/${ruid}` : `/projects/${puid}/tasks`;
    case "doc":
      return hit.resource_uid ? `/projects/${puid}/docs/${ruid}` : `/projects/${puid}/docs`;
    case "table":
      return hit.resource_uid ? `/projects/${puid}/tables/${ruid}` : `/projects/${puid}/tables`;
    case "record":
      if (hit.parent_uid) {
        return `/projects/${puid}/tables/${encodeURIComponent(hit.parent_uid)}/records/${ruid}`;
      }
      return hit.resource_uid
        ? `/projects/${puid}/tables?record=${ruid}`
        : `/projects/${puid}/tables`;
    case "workbook":
      return hit.resource_uid
        ? `/projects/${puid}/workbooks/${ruid}`
        : `/projects/${puid}/tables`;
    case "file":
      return hit.resource_uid
        ? `/projects/${puid}/files?file=${ruid}`
        : `/projects/${puid}/files`;
    case "comment": {
      const parent = hit.parent_uid?.trim() || "";
      if (!parent) return `/projects/${puid}`;
      const encParent = encodeURIComponent(parent);
      const title = hit.title?.toLowerCase() ?? "";
      if (
        parent.startsWith("doc-") ||
        title.startsWith("doc:") ||
        title.startsWith("document:")
      ) {
        return `/projects/${puid}/docs/${encParent}`;
      }
      if (
        parent.startsWith("wb-") ||
        parent.startsWith("wbk-") ||
        title.startsWith("workbook:")
      ) {
        return `/projects/${puid}/workbooks/${encParent}`;
      }
      if (
        parent.startsWith("tbl-") ||
        title.startsWith("table:") ||
        title.startsWith("tbl_table:")
      ) {
        return `/projects/${puid}/tables/${encParent}`;
      }
      if (
        parent.startsWith("rec-") ||
        title.startsWith("record:") ||
        title.startsWith("table_record:") ||
        title.startsWith("tbl_record:")
      ) {
        return `/projects/${puid}/tables?record=${encParent}`;
      }
      if (
        parent.startsWith("fil-") ||
        parent.startsWith("file-") ||
        title.startsWith("file:")
      ) {
        return `/projects/${puid}/files?file=${encParent}`;
      }
      return `/projects/${puid}/tasks/${encParent}`;
    }
    default:
      return `/projects/${puid}`;
  }
}

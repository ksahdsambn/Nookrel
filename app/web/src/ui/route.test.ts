import { describe, expect, it } from "vitest";
import {
  appRoute,
  buildSearchHitPath,
  clearAccountScopedStorageForUser,
  isPreservableAuthenticatedRoute,
  navigate,
  parseProjectSubRoute,
  parseRouteTarget,
} from "./route.svelte";

function createMemoryStorage(initial: Record<string, string> = {}) {
  const map = new Map<string, string>(Object.entries(initial));
  return {
    map,
    get length() {
      return map.size;
    },
    key(idx: number) {
      return Array.from(map.keys())[idx] ?? null;
    },
    removeItem(k: string) {
      map.delete(k);
    },
    clear() {
      map.clear();
    },
  };
}

describe("reactive router, deep-link parsing & account-scoped logout cleanup", () => {
  it("parses targets and updates reactive pathname + searchParams via navigate()", () => {
    expect(parseRouteTarget("/projects/prj-1/tables/tbl-2?record=rec-3#top")).toEqual({
      pathname: "/projects/prj-1/tables/tbl-2",
      search: "?record=rec-3",
    });

    navigate("/projects/prj-1/tables/tbl-2?record=rec-9&view=grid");
    expect(appRoute.pathname).toBe("/projects/prj-1/tables/tbl-2");
    expect(appRoute.search).toBe("?record=rec-9&view=grid");
    expect(appRoute.searchParams.get("record")).toBe("rec-9");
    expect(appRoute.searchParams.get("view")).toBe("grid");
  });

  it("preserves valid non-auth deep links across login while resetting guest/auth paths", () => {
    expect(isPreservableAuthenticatedRoute("/mine")).toBe(true);
    expect(isPreservableAuthenticatedRoute("/progress")).toBe(true);
    expect(isPreservableAuthenticatedRoute("/activity")).toBe(true);
    expect(isPreservableAuthenticatedRoute("/settings")).toBe(true);
    expect(isPreservableAuthenticatedRoute("/settings/backups")).toBe(true);
    expect(isPreservableAuthenticatedRoute("/account")).toBe(true);
    expect(isPreservableAuthenticatedRoute("/projects")).toBe(true);
    expect(isPreservableAuthenticatedRoute("/projects/prj-123/docs/doc-456")).toBe(true);

    expect(isPreservableAuthenticatedRoute("/")).toBe(false);
    expect(isPreservableAuthenticatedRoute("/login")).toBe(false);
    expect(isPreservableAuthenticatedRoute("/invite/tok-1")).toBe(false);
    expect(isPreservableAuthenticatedRoute("/reset-password/tok-2")).toBe(false);
    expect(isPreservableAuthenticatedRoute("/verify-email/tok-3")).toBe(false);
  });

  it("parses all canonical project sub-routes and query parameters", () => {
    expect(parseProjectSubRoute("prj-1", "/projects/prj-1/docs/doc-42")).toMatchObject({
      subTab: "docs",
      docUid: "doc-42",
    });
    expect(parseProjectSubRoute("prj-1", "/projects/prj-1/tables/tbl-7")).toMatchObject({
      subTab: "tables",
      tableUid: "tbl-7",
      recordUid: null,
      workbookUid: null,
    });
    expect(
      parseProjectSubRoute("prj-1", "/projects/prj-1/tables/tbl-7/records/rec-9"),
    ).toMatchObject({
      subTab: "tables",
      tableUid: "tbl-7",
      recordUid: "rec-9",
    });
    expect(
      parseProjectSubRoute("prj-1", "/projects/prj-1/tables/tbl-7", "?record=rec-55"),
    ).toMatchObject({
      subTab: "tables",
      tableUid: "tbl-7",
      recordUid: "rec-55",
    });
    expect(parseProjectSubRoute("prj-1", "/projects/prj-1/workbooks/wb-88")).toMatchObject({
      subTab: "tables",
      workbookUid: "wb-88",
    });
    expect(
      parseProjectSubRoute("prj-1", "/projects/prj-1/tables", "?workbook=wb-99"),
    ).toMatchObject({
      subTab: "tables",
      workbookUid: "wb-99",
    });
    expect(parseProjectSubRoute("prj-1", "/projects/prj-1/tasks/tsk-11")).toMatchObject({
      subTab: "tasks",
      taskUid: "tsk-11",
    });
  });

  it("generates canonical deep links for all global search hit types", () => {
    expect(
      buildSearchHitPath({
        resource_type: "project",
        resource_uid: "prj-1",
        parent_uid: "",
        project_uid: "prj-1",
      }),
    ).toBe("/projects/prj-1");

    expect(
      buildSearchHitPath({
        resource_type: "doc",
        resource_uid: "doc-1",
        parent_uid: "doc-1",
        project_uid: "prj-1",
      }),
    ).toBe("/projects/prj-1/docs/doc-1");

    expect(
      buildSearchHitPath({
        resource_type: "table",
        resource_uid: "tbl-1",
        parent_uid: "",
        project_uid: "prj-1",
      }),
    ).toBe("/projects/prj-1/tables/tbl-1");

    expect(
      buildSearchHitPath({
        resource_type: "record",
        resource_uid: "rec-2",
        parent_uid: "tbl-1",
        project_uid: "prj-1",
      }),
    ).toBe("/projects/prj-1/tables/tbl-1/records/rec-2");

    expect(
      buildSearchHitPath({
        resource_type: "workbook",
        resource_uid: "wb-3",
        parent_uid: "sht-1",
        project_uid: "prj-1",
      }),
    ).toBe("/projects/prj-1/workbooks/wb-3");

    expect(
      buildSearchHitPath({
        resource_type: "task",
        resource_uid: "tsk-4",
        parent_uid: "",
        project_uid: "prj-1",
      }),
    ).toBe("/projects/prj-1/tasks/tsk-4");

    expect(
      buildSearchHitPath({
        resource_type: "comment",
        resource_uid: "cmt-1",
        parent_uid: "doc-9",
        project_uid: "prj-1",
      }),
    ).toBe("/projects/prj-1/docs/doc-9");

    expect(
      buildSearchHitPath({
        resource_type: "file",
        resource_uid: "fil-7",
        parent_uid: "",
        project_uid: "prj-1",
      }),
    ).toBe("/projects/prj-1/files?file=fil-7");
  });

  it("deletes ONLY the logging-out user's drafts and leaves other accounts untouched", () => {
    const local = createMemoryStorage({
      "nookrel:draft:usr-alice:doc%3Adoc-1": '{"content":"alice secret"}',
      "nookrel:draft:v1:usr-alice:doc:hygiene": '{"content":"alice v1 draft"}',
      "nookrel:draft:usr-bob:doc%3Adoc-1": '{"content":"bob must survive"}',
      "nookrel:draft:v1:usr-bob:doc:hygiene": '{"content":"bob v1 must survive"}',
      "nookrel.projects.viewMode.usr-alice": "list",
      "nookrel.projects.viewMode.usr-bob": "cards",
      "nookrel.guest.locale": "en",
    });
    const session = createMemoryStorage({ temp: "1" });

    clearAccountScopedStorageForUser(local, session, "usr-alice");

    expect(local.map.has("nookrel:draft:usr-alice:doc%3Adoc-1")).toBe(false);
    expect(local.map.has("nookrel:draft:v1:usr-alice:doc:hygiene")).toBe(false);
    expect(local.map.has("nookrel.projects.viewMode.usr-alice")).toBe(false);
    expect(local.map.get("nookrel:draft:usr-bob:doc%3Adoc-1")).toBe(
      '{"content":"bob must survive"}',
    );
    expect(local.map.get("nookrel:draft:v1:usr-bob:doc:hygiene")).toBe(
      '{"content":"bob v1 must survive"}',
    );
    expect(local.map.get("nookrel.projects.viewMode.usr-bob")).toBe("cards");
    expect(local.map.get("nookrel.guest.locale")).toBe("en");
    expect(session.map.size).toBe(0);
  });
});

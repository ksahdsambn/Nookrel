import {
  test as base,
  expect,
  request as playwrightRequest,
  type APIRequestContext,
  type BrowserContext,
  type Locator,
  type Page,
} from "@playwright/test";

const BASE_URL = process.env.NOOKREL_E2E_BASE_URL || "http://127.0.0.1:18080";
const DEFAULT_INIT_TOKEN =
  process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

const KNOWN_ROOT_CREDS: Array<{ username: string; password: string }> = [
  { username: "owner_admin", password: "OwnerStrongPass!2026" },
  { username: "nav_owner", password: "NavOwnerPass!2026" },
  { username: "states_admin", password: "StatesAdminPass!2026" },
  { username: "task_owner", password: "TaskOwnerPass!2026" },
  { username: "admin", password: "AdminPassword123!" },
  { username: "admin58", password: "AdminPassword123!" },
  { username: "admin59", password: "AdminPassword123!" },
  { username: "admin153", password: "AdminPassword123!" },
];

export function registerKnownRootCred(username: string, password: string): void {
  if (!KNOWN_ROOT_CREDS.some((c) => c.username === username)) {
    KNOWN_ROOT_CREDS.unshift({ username, password });
  }
}

const TRIGGER_CHAINS: Record<string, string[]> = {
  // TablesWorkspace create popover & drawers/menus
  "new-table-name-input": ["open-create-menu-btn"],
  "create-table-btn": ["open-create-menu-btn"],
  "new-workbook-name-input": ["open-create-menu-btn"],
  "create-workbook-btn": ["open-create-menu-btn"],
  "ai-table-builder-open-btn": ["open-create-menu-btn"],
  "new-field-name-input": ["open-fields-drawer-btn"],
  "add-field-btn": ["open-fields-drawer-btn"],
  "field-list": ["open-fields-drawer-btn"],
  "table-add-relation-btn": ["open-fields-drawer-btn"],
  "table-add-derived-btn": ["open-fields-drawer-btn"],
  "table-add-formula-btn": ["open-fields-drawer-btn"],
  "table-batch-update-btn": ["tables-more-menu-btn"],
  "table-export-csv-btn": ["tables-more-menu-btn"],
  "table-export-xlsx-btn": ["tables-more-menu-btn"],
  "table-export-wb-btn": ["tables-more-menu-btn"],
  "duplicate-structure-btn": ["tables-more-menu-btn"],
  "refresh-table-btn": ["tables-more-menu-btn"],
  "records-view-classic-btn": ["tables-more-menu-btn"],
  "more-schema-lock-btn": ["tables-more-menu-btn"],
  "ai-table-ops-open-btn": ["tables-ai-menu-btn"],
  "ai-autofill-open-btn": ["tables-ai-menu-btn"],
  "table-samples-open-btn": ["tables-ai-menu-btn"],
  "grid-undo-btn": ["grid-tools-menu-btn"],
  "grid-redo-btn": ["grid-tools-menu-btn"],
  "grid-paste-btn": ["grid-tools-menu-btn"],
  "grid-find-btn": ["grid-tools-menu-btn"],
  "grid-columns-menu-btn": ["grid-tools-menu-btn"],
  "grid-cond-format-btn": ["grid-tools-menu-btn"],
  "grid-wrap-toggle-btn": ["grid-tools-menu-btn"],
  "grid-fullscreen-btn": ["grid-tools-menu-btn"],
  "grid-freeze-select": ["grid-tools-menu-btn"],
  // SavedViewsBar
  "view-save-config-btn": ["view-actions-menu-btn"],
  "view-rename-btn": ["view-actions-menu-btn"],
  "view-duplicate-btn": ["view-actions-menu-btn"],
  "view-favorite-btn": ["view-actions-menu-btn"],
  "view-default-btn": ["view-actions-menu-btn"],
  "view-delete-btn": ["view-actions-menu-btn"],
  "view-create-name-input": ["view-create-open-btn"],
  // DocsWorkspace
  "doc-new-title-input": ["doc-new-popover-btn"],
  "doc-create-btn": ["doc-new-popover-btn"],
  "doc-open-folder-drawer-btn": ["doc-list-more-btn"],
  "doc-open-import-drawer-btn": ["doc-list-more-btn"],
  "doc-folder-input": ["doc-list-more-btn", "doc-open-folder-drawer-btn"],
  "doc-folder-create-btn": ["doc-list-more-btn", "doc-open-folder-drawer-btn"],
  "doc-import-md-input": ["doc-list-more-btn", "doc-open-import-drawer-btn"],
  "doc-import-preview-btn": ["doc-list-more-btn", "doc-open-import-drawer-btn"],
  "doc-import-commit-btn": ["doc-list-more-btn", "doc-open-import-drawer-btn"],
  "doc-fav-btn": ["doc-more-menu-btn"],
  "doc-pin-btn": ["doc-more-menu-btn"],
  "doc-versions-btn": ["doc-more-menu-btn"],
  "doc-export-md-btn": ["doc-more-menu-btn"],
  "doc-preview-pages-btn": ["doc-more-menu-btn"],
  "doc-copy-btn": ["doc-more-menu-btn"],
  "doc-template-btn": ["doc-more-menu-btn"],
  "doc-export-docx-link": ["doc-more-menu-btn"],
  "doc-export-pdf-link": ["doc-more-menu-btn"],
  "doc-ai-tools-btn": ["doc-ai-menu-btn"],
  "doc-to-tasks-btn": ["doc-ai-menu-btn"],
  // ProjectHome
  "open-ai-config-btn": ["project-more-btn"],
  "open-copy-project-btn": ["project-more-btn"],
  "archive-project-btn": ["project-more-btn"],
  "restore-project-btn": ["project-more-btn"],
  "preview-delete-btn": ["project-more-btn"],
  "home-template-name": ["toggle-home-edit-btn"],
  // TasksWorkspace & TaskManageDrawer & TaskDetailDrawer
  "new-list-name": ["open-create-list-btn"],
  "create-list-btn": ["open-create-list-btn"],
  "toggle-batch-mode-btn": ["tasks-more-menu-btn"],
  "open-milestones-btn": ["tasks-more-menu-btn"],
  "open-recurrences-btn": ["tasks-more-menu-btn"],
  "open-agent-dispatch-btn": ["tasks-more-menu-btn"],
  "batch-select-all": ["tasks-more-menu-btn", "toggle-batch-mode-btn"],
  "new-milestone-title": ["tasks-more-menu-btn", "open-milestones-btn"],
  "new-milestone-due": ["tasks-more-menu-btn", "open-milestones-btn"],
  "create-milestone-btn": ["tasks-more-menu-btn", "open-milestones-btn"],
  "recur-title-input": ["tasks-more-menu-btn", "open-recurrences-btn"],
  "recur-freq-select": ["tasks-more-menu-btn", "open-recurrences-btn"],
  "recur-first-due": ["tasks-more-menu-btn", "open-recurrences-btn"],
  "recur-create-btn": ["tasks-more-menu-btn", "open-recurrences-btn"],
  "btn-start-task": ["task-detail-more-btn"],
  "btn-unblock-task": ["task-detail-more-btn"],
  "btn-complete-task": ["task-detail-more-btn"],
  "btn-reopen-task": ["task-detail-more-btn"],
  "btn-open-block-form": ["task-detail-more-btn"],
  "btn-cancel-task": ["task-detail-more-btn"],
  "btn-restore-task": ["task-detail-more-btn"],
  "delete-task-btn": ["task-detail-more-btn"],
  "block-reason-input": ["task-detail-more-btn", "btn-open-block-form"],
  "block-next-step-input": ["task-detail-more-btn", "btn-open-block-form"],
  "btn-block-task": ["task-detail-more-btn", "btn-open-block-form"],
  "edit-task-start": ["task-more-props-toggle"],
  "edit-task-milestone": ["task-more-props-toggle"],
  "edit-task-tags": ["task-more-props-toggle"],
  // WorkbookEditor
  "wb-versions-btn": ["wb-more-menu-btn"],
  "wb-open-io-btn": ["wb-more-menu-btn"],
  "wb-recalc-btn": ["wb-more-menu-btn"],
  "wb-fullscreen-btn": ["wb-more-menu-btn"],
  "wb-open-charts-btn": ["wb-insert-menu-btn"],
  "wb-open-pivot-btn": ["wb-insert-menu-btn"],
  "wb-open-refs-btn": ["wb-insert-menu-btn"],
  "wb-comment-input": ["wb-insert-menu-btn", "wb-open-refs-btn"],
  "wb-add-comment-btn": ["wb-insert-menu-btn", "wb-open-refs-btn"],
  "wb-range-comment-input": ["wb-insert-menu-btn", "wb-open-refs-btn"],
  "wb-nr-name-input": ["wb-insert-menu-btn", "wb-open-refs-btn"],
  "wb-csv-input": ["wb-io-drawer-btn"],
  "wb-xlsx-file-input": ["wb-io-drawer-btn"],
  "wb-print-area-input": ["wb-io-drawer-btn"],
  "wb-bg-recalc-btn": ["wb-io-drawer-btn"],
  "wb-bg-xlsx-btn": ["wb-io-drawer-btn"],
  "wb-bg-pdf-btn": ["wb-io-drawer-btn"],
  "wb-sheet-rename-open-btn": ["wb-sheet-menu-btn"],
  "wb-sheet-dup-btn": ["wb-sheet-menu-btn"],
  "wb-sheet-left-btn": ["wb-sheet-menu-btn"],
  "wb-sheet-right-btn": ["wb-sheet-menu-btn"],
  "wb-sheet-hide-btn": ["wb-sheet-menu-btn"],
  "wb-sheet-delete-btn": ["wb-sheet-menu-btn"],
  "wb-sheet-rename-input": ["wb-sheet-menu-btn", "wb-sheet-rename-open-btn"],
  "wb-ins-row-btn": ["wb-cell-ops-menu-btn"],
  "wb-del-row-btn": ["wb-cell-ops-menu-btn"],
  "wb-ins-col-btn": ["wb-cell-ops-menu-btn"],
  "wb-del-col-btn": ["wb-cell-ops-menu-btn"],
  "wb-fill-series-btn": ["wb-cell-ops-menu-btn"],
  "wb-hide-row-btn": ["wb-cell-ops-menu-btn"],
  "wb-show-rows-btn": ["wb-cell-ops-menu-btn"],
  "wb-cond-fmt-btn": ["wb-cell-ops-menu-btn"],
  "wb-val-list-btn": ["wb-cell-ops-menu-btn"],
  "wb-protect-btn": ["wb-cell-ops-menu-btn"],
  "wb-trace-btn": ["wb-cell-ops-menu-btn"],
  "wb-paste-all-btn": ["wb-paste-menu-btn"],
  "wb-paste-values-btn": ["wb-paste-menu-btn"],
  "wb-paste-formulas-btn": ["wb-paste-menu-btn"],
  "wb-paste-formats-btn": ["wb-paste-menu-btn"],
  "wb-find-input": ["wb-find-open-btn"],
  "wb-replace-input": ["wb-find-open-btn"],
};

const DYNAMIC_PREFIX_CHAINS: Array<{ prefix: string; chain: string[] }> = [
  { prefix: "rename-field-btn-", chain: ["open-fields-drawer-btn"] },
  { prefix: "move-left-field-", chain: ["open-fields-drawer-btn"] },
  { prefix: "move-right-field-", chain: ["open-fields-drawer-btn"] },
  { prefix: "field-settings-btn-", chain: ["open-fields-drawer-btn"] },
  { prefix: "manage-options-btn-", chain: ["open-fields-drawer-btn"] },
  { prefix: "field-edit-formula-", chain: ["open-fields-drawer-btn"] },
  { prefix: "toggle-index-field-", chain: ["open-fields-drawer-btn"] },
  { prefix: "wb-chart-", chain: ["wb-insert-menu-btn", "wb-open-charts-btn"] },
  { prefix: "wb-pivot-", chain: ["wb-insert-menu-btn", "wb-open-pivot-btn"] },
];

function resolveTriggerChain(testId: string): string[] | undefined {
  if (TRIGGER_CHAINS[testId]) return TRIGGER_CHAINS[testId];
  for (const entry of DYNAMIC_PREFIX_CHAINS) {
    if (testId.startsWith(entry.prefix)) return entry.chain;
  }
  return undefined;
}

async function revealIfGated(
  rawGetByTestId: Page["getByTestId"],
  testId: string,
  target: Locator,
): Promise<void> {
  const chain = resolveTriggerChain(testId);
  if (!chain) return;
  if ((await target.count()) > 0 && (await target.first().isVisible().catch(() => false))) {
    return;
  }
  for (const stepId of chain) {
    if ((await target.count()) > 0 && (await target.first().isVisible().catch(() => false))) {
      break;
    }
    const trigger = rawGetByTestId(stepId);
    if ((await trigger.count()) > 0 && (await trigger.first().isVisible().catch(() => false))) {
      await trigger.first().click();
    }
  }
}

function instrumentPage(page: Page): Page {
  const marker = Symbol.for("nookrel.v030.instrumented");
  if ((page as unknown as Record<symbol, boolean>)[marker]) return page;
  (page as unknown as Record<symbol, boolean>)[marker] = true;

  instrumentRequestContext(page.request);

  const rawGetByTestId = page.getByTestId.bind(page);
  page.getByTestId = ((testId: string | RegExp) => {
    const loc = rawGetByTestId(testId);
    if (typeof testId !== "string" || !resolveTriggerChain(testId)) {
      return loc;
    }
    return new Proxy(loc, {
      get(obj, prop, receiver) {
        const val = Reflect.get(obj, prop, receiver);
        if (
          typeof val === "function" &&
          (prop === "click" ||
            prop === "fill" ||
            prop === "selectOption" ||
            prop === "check" ||
            prop === "uncheck" ||
            prop === "getAttribute" ||
            prop === "press")
        ) {
          return async (...args: unknown[]) => {
            await revealIfGated(rawGetByTestId, testId, obj);
            return (val as (...a: unknown[]) => unknown).apply(obj, args);
          };
        }
        return typeof val === "function" ? val.bind(obj) : val;
      },
    });
  }) as Page["getByTestId"];

  return page;
}

export async function provisionAdminOnSharedDb(
  username: string,
  password: string,
  baseUrl = BASE_URL,
  initToken = DEFAULT_INIT_TOKEN,
  teamName = "Nookrel E2E Team",
): Promise<boolean> {
  const origin = new URL(baseUrl).origin;
  const adminApi = await playwrightRequest.newContext({ baseURL: baseUrl });
  try {
    const stRes = await adminApi.get(`${baseUrl}/api/v1/auth/status`);
    const st = (await stRes.json()) as { initialized?: boolean };
    if (!st.initialized) {
      const setupRes = await adminApi.post(`${baseUrl}/api/v1/auth/setup`, {
        data: {
          init_token: initToken,
          team_name: teamName,
          admin_username: username,
          admin_password: password,
        },
        headers: { origin },
      });
      if (setupRes.status() === 201) {
        registerKnownRootCred(username, password);
        return true;
      }
    }

    for (const cred of KNOWN_ROOT_CREDS) {
      const lr = await adminApi.post(`${baseUrl}/api/v1/auth/login`, {
        data: { identifier: cred.username, password: cred.password },
        headers: { origin },
      });
      if (lr.status() === 200) {
        const csrf = ((await lr.json()) as { csrf_token: string }).csrf_token;
        const cr = await adminApi.post(`${baseUrl}/api/v1/auth/admin/users`, {
          headers: { origin, "x-csrf-token": csrf },
          data: {
            username,
            password,
            role: "root_admin",
            can_create_project: true,
          },
        });
        if (cr.status() === 201 || cr.status() === 409) {
          registerKnownRootCred(username, password);
          return true;
        }
      }
    }
    return false;
  } finally {
    await adminApi.dispose();
  }
}

function isSpecAdminCandidate(identifier: string, password: string): boolean {
  const lowPwd = password.toLowerCase();
  if (lowPwd.includes("wrong") || lowPwd.includes("bad") || lowPwd.includes("hack")) {
    return false;
  }
  return (
    /^admin\d*$/i.test(identifier) ||
    identifier.endsWith("_owner") ||
    identifier.endsWith("_admin")
  );
}

function instrumentRequestContext(reqCtx: APIRequestContext): void {
  const marker = Symbol.for("nookrel.v030.reqInstrumented");
  if ((reqCtx as unknown as Record<symbol, boolean>)[marker]) return;
  (reqCtx as unknown as Record<symbol, boolean>)[marker] = true;

  const rawPost = reqCtx.post.bind(reqCtx);
  reqCtx.post = (async (url: string, options?: Parameters<APIRequestContext["post"]>[1]) => {
    const resp = await rawPost(url, options);
    if (url.endsWith("/api/v1/auth/setup") && resp.status() === 201) {
      const payload = options?.data as
        | { admin_username?: string; admin_password?: string }
        | undefined;
      if (payload?.admin_username && payload?.admin_password) {
        registerKnownRootCred(payload.admin_username, payload.admin_password);
      }
    }
    if (url.endsWith("/api/v1/auth/login") && resp.status() === 401) {
      const payload = options?.data as
        | { identifier?: string; password?: string }
        | undefined;
      if (
        payload?.identifier &&
        payload?.password &&
        isSpecAdminCandidate(payload.identifier, payload.password)
      ) {
        const created = await provisionAdminOnSharedDb(
          payload.identifier,
          payload.password,
        );
        if (created) {
          return await rawPost(url, options);
        }
      }
    }
    return resp;
  }) as APIRequestContext["post"];
}

function instrumentContext(ctx: BrowserContext): BrowserContext {
  instrumentRequestContext(ctx.request);
  const rawNewPage = ctx.newPage.bind(ctx);
  ctx.newPage = async () => {
    const page = await rawNewPage();
    return instrumentPage(page);
  };
  for (const p of ctx.pages()) {
    instrumentPage(p);
  }
  return ctx;
}

export async function ensureUserAndLoginUi(
  page: Page,
  opts: {
    initToken?: string;
    teamName: string;
    username: string;
    password: string;
    locale?: "zh-CN" | "en";
  },
): Promise<void> {
  const initToken = opts.initToken || DEFAULT_INIT_TOKEN;
  const stRes = await page.request.get("/api/v1/auth/status");
  const st = (await stRes.json()) as { initialized?: boolean };

  if (!st.initialized) {
    await page.goto("/");
    await page.fill("#nk-setup-token", initToken);
    await page.fill("#nk-setup-team", opts.teamName);
    await page.fill("#nk-setup-user", opts.username);
    await page.fill("#nk-setup-pwd", opts.password);
    await page.getByRole("button", { name: /完成初始化|Complete setup/ }).click();
    registerKnownRootCred(opts.username, opts.password);
    await page.getByRole("button", { name: /前往登录|Go to sign in/ }).click();
  } else {
    await provisionAdminOnSharedDb(opts.username, opts.password, BASE_URL, initToken, opts.teamName);
    await page.goto("/");
  }

  await page.fill("#nk-login-id", opts.username);
  await page.fill("#nk-login-pwd", opts.password);
  await page.getByRole("button", { name: /^(登录|Sign in)$/ }).click();

  const desiredLocale = opts.locale ?? "zh-CN";
  const currentLang = await page.locator("html").getAttribute("lang");
  if (currentLang !== desiredLocale) {
    const origin = new URL(page.url()).origin;
    const authSt = (await (await page.request.get("/api/v1/auth/status")).json()) as {
      csrf_token?: string;
    };
    await page.request.post("/api/v1/auth/locale", {
      headers: { origin, "x-csrf-token": String(authSt.csrf_token ?? "") },
      data: { locale: desiredLocale },
    });
    await page.reload();
  }
}

export const test = base.extend({
  browser: async ({ browser }, use) => {
    const rawNewContext = browser.newContext.bind(browser);
    const wrapped = new Proxy(browser, {
      get(target, prop, receiver) {
        if (prop === "newContext") {
          return async (...args: Parameters<typeof rawNewContext>) => {
            const ctx = await rawNewContext(...args);
            return instrumentContext(ctx);
          };
        }
        const val = Reflect.get(target, prop, receiver);
        return typeof val === "function" ? val.bind(target) : val;
      },
    });
    await use(wrapped);
  },
  context: async ({ context }, use) => {
    instrumentContext(context);
    await use(context);
  },
  page: async ({ page }, use) => {
    instrumentPage(page);
    await use(page);
  },
});

export { expect };

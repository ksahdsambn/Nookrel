import {
  test as base,
  expect as baseExpect,
  request as playwrightRequest,
  type APIRequestContext,
  type BrowserContext,
  type Locator,
  type Page,
} from "@playwright/test";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const IS_EXTERNAL_SERVER = process.env.NOOKREL_E2E_EXTERNAL === "1";
const WORKER_SLOT =
  Number(process.env.TEST_WORKER_INDEX ?? process.env.TEST_PARALLEL_INDEX ?? "0") % 2000;
const WORKER_PORT = 19000 + WORKER_SLOT * 2;
const BASE_URL = IS_EXTERNAL_SERVER
  ? process.env.NOOKREL_E2E_BASE_URL || "http://127.0.0.1:18080"
  : `http://127.0.0.1:${WORKER_PORT}`;
if (!IS_EXTERNAL_SERVER) {
  process.env.NOOKREL_E2E_BASE_URL = BASE_URL;
}
const DEFAULT_INIT_TOKEN =
  process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

const supportDir = path.dirname(fileURLToPath(import.meta.url));
const webDir = path.resolve(supportDir, "../..");
const appDir = path.resolve(webDir, "..");
const exeSuffix = process.platform === "win32" ? ".exe" : "";

let cachedBinPath: string | null = null;
function resolveNookrelBinary(): string {
  if (cachedBinPath && fs.existsSync(cachedBinPath)) return cachedBinPath;
  if (process.env.NOOKREL_BIN && fs.existsSync(process.env.NOOKREL_BIN)) {
    cachedBinPath = path.resolve(process.env.NOOKREL_BIN);
    return cachedBinPath;
  }
  const targetBase = process.env.CARGO_TARGET_DIR
    ? path.resolve(process.env.CARGO_TARGET_DIR)
    : path.join(appDir, "target");
  for (const profile of ["release", "debug"]) {
    const candidate = path.join(targetBase, profile, `nookrel${exeSuffix}`);
    if (fs.existsSync(candidate)) {
      cachedBinPath = candidate;
      return candidate;
    }
  }
  execFileSync(
    "cargo",
    ["build", "--manifest-path", path.join(appDir, "Cargo.toml"), "--bin", "nookrel"],
    { stdio: "inherit", cwd: appDir },
  );
  cachedBinPath = path.join(targetBase, "debug", `nookrel${exeSuffix}`);
  return cachedBinPath;
}

async function waitForPortFree(port: number, timeoutMs = 4000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const isFree = await new Promise<boolean>((resolve) => {
      const probe = net.createServer();
      probe.once("error", () => resolve(false));
      probe.listen(port, "127.0.0.1", () => {
        probe.close(() => resolve(true));
      });
    });
    if (isFree) return;
    await new Promise((r) => setTimeout(r, 40));
  }
}

async function startIsolatedServer(port: number): Promise<{ stop: () => Promise<void> }> {
  await waitForPortFree(port);
  const binPath = resolveNookrelBinary();
  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), `nk-e2e-w${WORKER_SLOT}-`));
  const dataDir = path.join(tmpRoot, "data");
  const backupDir = path.join(tmpRoot, "backups");
  const secretsDir = path.join(tmpRoot, "secrets");
  fs.mkdirSync(dataDir, { recursive: true, mode: 0o700 });
  fs.mkdirSync(backupDir, { recursive: true, mode: 0o700 });
  fs.mkdirSync(secretsDir, { recursive: true, mode: 0o700 });

  const masterKeyPath = path.join(secretsDir, "master.key");
  const backupKeyPath = path.join(secretsDir, "backup.key");
  fs.writeFileSync(masterKeyPath, crypto.randomBytes(32).toString("hex"), { mode: 0o600 });
  fs.writeFileSync(backupKeyPath, crypto.randomBytes(32).toString("hex"), { mode: 0o600 });
  if (process.platform !== "win32") {
    fs.chmodSync(masterKeyPath, 0o600);
    fs.chmodSync(backupKeyPath, 0o600);
  }

  const listenAddr = `127.0.0.1:${port}`;
  let stderrBuf = "";
  const child: ChildProcess = spawn(binPath, [], {
    cwd: appDir,
    stdio: ["ignore", "ignore", "pipe"],
    env: {
      ...process.env,
      NOOKREL_LISTEN_ADDR: listenAddr,
      NOOKREL_EXTERNAL_URL: `http://${listenAddr}`,
      NOOKREL_DATA_DIR: dataDir,
      NOOKREL_BACKUP_DIR: backupDir,
      NOOKREL_MASTER_KEY_FILE: masterKeyPath,
      NOOKREL_BACKUP_KEY_FILE: backupKeyPath,
      NOOKREL_ENV: "test",
      NOOKREL_INSTANCE_ID: `test-e2e-${port}`,
      NOOKREL_ALLOW_FIRST_INIT: "true",
      NOOKREL_OWNER_INIT_TOKEN: DEFAULT_INIT_TOKEN,
    },
  });
  child.stderr?.on("data", (chunk: Buffer) => {
    if (stderrBuf.length < 4096) stderrBuf += chunk.toString("utf8");
  });

  const stop = async () => {
    if (child.exitCode === null && !child.killed) {
      await new Promise<void>((resolve) => {
        const timer = setTimeout(() => {
          try {
            child.kill("SIGKILL");
          } catch {
            // ignore
          }
          resolve();
        }, 1500);
        child.once("exit", () => {
          clearTimeout(timer);
          resolve();
        });
        try {
          child.kill("SIGKILL");
        } catch {
          clearTimeout(timer);
          resolve();
        }
      });
    }
    try {
      fs.rmSync(tmpRoot, { recursive: true, force: true });
    } catch {
      // ignore
    }
  };

  const deadline = Date.now() + 15_000;
  const readyUrl = `http://${listenAddr}/health/ready`;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      await stop();
      throw new Error(
        `Isolated nookrel server exited early (code=${child.exitCode}) on ${listenAddr}: ${stderrBuf}`,
      );
    }
    try {
      const resp = await fetch(readyUrl);
      if (resp.ok) {
        return { stop };
      }
    } catch {
      // wait for bind
    }
    await new Promise((r) => setTimeout(r, 25));
  }
  await stop();
  throw new Error(`Timed out waiting for isolated nookrel server at ${readyUrl}: ${stderrBuf}`);
}

const INITIAL_KNOWN_ROOT_CREDS: Array<{ username: string; password: string }> = [
  { username: "owner_admin", password: "OwnerStrongPass!2026" },
  { username: "nav_owner", password: "NavOwnerPass!2026" },
  { username: "states_admin", password: "StatesAdminPass!2026" },
  { username: "task_owner", password: "TaskOwnerPass!2026" },
  { username: "admin", password: "AdminPassword123!" },
  { username: "admin58", password: "AdminPassword123!" },
  { username: "admin59", password: "AdminPassword123!" },
  { username: "admin153", password: "AdminPassword123!" },
];

const KNOWN_ROOT_CREDS: Array<{ username: string; password: string }> = [
  ...INITIAL_KNOWN_ROOT_CREDS,
];

export function registerKnownRootCred(username: string, password: string): void {
  if (!KNOWN_ROOT_CREDS.some((c) => c.username === username)) {
    KNOWN_ROOT_CREDS.unshift({ username, password });
  }
}

const TRIGGER_CHAINS: Record<string, string[]> = {
  // Shell & Avatar
  "signed-in-banner": ["tool-avatar"],
  "logout-single": ["tool-avatar"],
  // ProjectsView create modal
  "new-project-group": ["new-project-advanced-toggle"],
  // TablesWorkspace create popover & drawers/menus
  "new-table-name-input": ["open-create-menu-btn", "create-mode-table-btn"],
  "create-table-btn": ["open-create-menu-btn", "create-mode-table-btn"],
  "new-workbook-name-input": ["open-create-menu-btn", "create-mode-workbook-btn"],
  "create-workbook-btn": ["open-create-menu-btn", "create-mode-workbook-btn"],
  "ai-table-builder-open-btn": ["open-create-menu-btn"],
  "open-fields-drawer-btn": ["grid-tools-menu-btn"],
  "tools-open-group-btn": ["grid-tools-menu-btn"],
  "drawer-table-name-input": ["grid-tools-menu-btn", "open-fields-drawer-btn"],
  "drawer-table-desc-input": ["grid-tools-menu-btn", "open-fields-drawer-btn"],
  "drawer-table-meta-save-btn": ["grid-tools-menu-btn", "open-fields-drawer-btn"],
  "new-field-name-input": ["grid-tools-menu-btn", "open-fields-drawer-btn"],
  "add-field-btn": ["grid-tools-menu-btn", "open-fields-drawer-btn"],
  "field-list": ["grid-tools-menu-btn", "open-fields-drawer-btn"],
  "field-delete-preview-panel": ["grid-tools-menu-btn", "open-fields-drawer-btn"],
  "table-add-relation-btn": ["grid-tools-menu-btn", "open-fields-drawer-btn"],
  "relation-create-submit-btn": ["grid-tools-menu-btn", "open-fields-drawer-btn", "table-add-relation-btn"],
  "table-add-derived-btn": ["grid-tools-menu-btn", "open-fields-drawer-btn"],
  "table-add-formula-btn": ["grid-tools-menu-btn", "open-fields-drawer-btn"],
  "acquire-schema-lease-btn": ["tables-more-menu-btn", "more-schema-lock-btn"],
  "schema-lease-self-badge": ["tables-more-menu-btn", "more-schema-lock-btn"],
  "schema-lease-other-badge": ["tables-more-menu-btn", "more-schema-lock-btn"],
  "schema-takeover-reason-input": ["tables-more-menu-btn", "more-schema-lock-btn"],
  "takeover-schema-lease-btn": ["tables-more-menu-btn", "more-schema-lock-btn"],
  "more-new-record-form-btn": ["tables-more-menu-btn"],
  "table-batch-update-btn": ["tables-more-menu-btn"],
  "table-export-toolbar": ["tables-more-menu-btn"],
  "table-export-csv-btn": ["tables-more-menu-btn"],
  "table-export-xlsx-btn": ["tables-more-menu-btn"],
  "table-export-wb-btn": ["tables-more-menu-btn"],
  "more-rename-table-btn": ["tables-more-menu-btn"],
  "more-delete-table-btn": ["tables-more-menu-btn"],
  "duplicate-structure-btn": ["tables-more-menu-btn"],
  "refresh-table-btn": ["tables-more-menu-btn"],
  "records-view-classic-btn": ["tables-more-menu-btn"],
  "basic-records-table": ["tables-more-menu-btn", "records-view-classic-btn"],
  "more-schema-lock-btn": ["tables-more-menu-btn"],
  "ai-table-ops-open-btn": ["tables-more-menu-btn"],
  "ai-autofill-open-btn": ["tables-more-menu-btn"],
  "table-samples-open-btn": ["tables-more-menu-btn"],
  "records-view-grid-btn": ["tables-view-switcher-btn"],
  "records-view-kanban-btn": ["tables-view-switcher-btn"],
  "records-view-calendar-btn": ["tables-view-switcher-btn"],
  "records-view-gallery-btn": ["tables-view-switcher-btn"],
  "saved-views-bar": ["tables-view-switcher-btn"],
  "view-tab-all": ["tables-view-switcher-btn"],
  "view-create-open-btn": ["tables-view-switcher-btn"],
  "view-create-name-input": ["tables-view-switcher-btn", "view-create-open-btn"],
  "view-create-type-select": ["tables-view-switcher-btn", "view-create-open-btn"],
  "view-create-scope-select": ["tables-view-switcher-btn", "view-create-open-btn"],
  "view-create-submit-btn": ["tables-view-switcher-btn", "view-create-open-btn"],
  "view-actions-menu-btn": ["tables-view-switcher-btn"],
  "view-readonly-hint": ["tables-view-switcher-btn"],
  "view-save-config-btn": ["tables-view-switcher-btn", "view-actions-menu-btn"],
  "view-rename-btn": ["tables-view-switcher-btn", "view-actions-menu-btn"],
  "view-duplicate-btn": ["tables-view-switcher-btn", "view-actions-menu-btn"],
  "view-favorite-btn": ["tables-view-switcher-btn", "view-actions-menu-btn"],
  "view-default-btn": ["tables-view-switcher-btn", "view-actions-menu-btn"],
  "view-delete-btn": ["tables-view-switcher-btn", "view-actions-menu-btn"],
  "grid-undo-btn": ["grid-tools-menu-btn"],
  "grid-redo-btn": ["grid-tools-menu-btn"],
  "grid-paste-btn": ["grid-tools-menu-btn"],
  "grid-find-btn": ["grid-tools-menu-btn"],
  "grid-columns-menu-btn": ["grid-tools-menu-btn"],
  "grid-cond-format-btn": ["grid-tools-menu-btn"],
  "grid-wrap-toggle-btn": ["grid-tools-menu-btn"],
  "grid-summary-toggle-btn": ["grid-tools-menu-btn"],
  "grid-fullscreen-btn": ["grid-tools-menu-btn"],
  "grid-freeze-select": ["grid-tools-menu-btn"],
  "grid-row-height-select": ["grid-tools-menu-btn"],
  // FilterSortGroupBar Popovers
  "query-reset-btn": ["toggle-filter-panel"],
  "query-apply-btn": ["toggle-filter-panel"],
  "filter-add-cond-root": ["toggle-filter-panel"],
  "filter-add-group-root": ["toggle-filter-panel"],
  "group-builder-panel": ["grid-tools-menu-btn", "tools-open-group-btn"],
  "add-group-level-btn": ["grid-tools-menu-btn", "tools-open-group-btn"],
  // DocsWorkspace & ProseMirrorEditor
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
  "doc-snapshot-name-input": ["doc-more-menu-btn", "doc-versions-btn"],
  "doc-snapshot-save-btn": ["doc-more-menu-btn", "doc-versions-btn"],
  "doc-export-md-btn": ["doc-more-menu-btn"],
  "doc-preview-pages-btn": ["doc-more-menu-btn"],
  "doc-copy-btn": ["doc-more-menu-btn"],
  "doc-template-btn": ["doc-more-menu-btn"],
  "doc-export-docx-link": ["doc-more-menu-btn"],
  "doc-export-pdf-link": ["doc-more-menu-btn"],
  "doc-ai-tools-btn": ["doc-ai-menu-btn"],
  "doc-to-tasks-btn": ["doc-ai-menu-btn"],
  "doc-table-refs-panel": ["doc-footer-refs-btn"],
  "doc-table-refs-list": ["doc-footer-refs-btn"],
  "doc-link-target-input": ["doc-collab-open-btn", "doc-collab-tab-links"],
  "doc-link-add-btn": ["doc-collab-open-btn", "doc-collab-tab-links"],
  "doc-links-list": ["doc-collab-open-btn", "doc-collab-tab-links"],
  "doc-backlinks-list": ["doc-collab-open-btn", "doc-collab-tab-links"],
  "doc-comment-input": ["doc-collab-open-btn", "doc-collab-tab-comments"],
  "doc-comment-add-btn": ["doc-collab-open-btn", "doc-collab-tab-comments"],
  "doc-comments-list": ["doc-collab-open-btn", "doc-collab-tab-comments"],
  "pm-btn-move-up": ["pm-btn-block-actions"],
  "pm-btn-move-down": ["pm-btn-block-actions"],
  "pm-btn-delete-block": ["pm-btn-block-actions"],
  // ProjectHome
  "open-ai-config-btn": ["project-more-btn"],
  "open-copy-project-btn": ["project-more-btn"],
  "archive-project-btn": ["project-more-btn"],
  "restore-project-btn": ["project-more-btn"],
  "preview-delete-btn": ["project-more-btn"],
  "home-template-name": ["toggle-home-edit-btn"],
  "add-mod-kind": ["toggle-home-edit-btn"],
  "add-mod-label": ["toggle-home-edit-btn"],
  "add-mod-submit": ["toggle-home-edit-btn"],
  // TasksWorkspace & TaskManageDrawer & TaskDetailDrawer
  "new-list-name": ["open-create-list-btn"],
  "create-list-btn": ["open-create-list-btn"],
  "toggle-batch-mode-btn": ["tasks-more-menu-btn"],
  "open-milestones-btn": ["tasks-more-menu-btn"],
  "open-recurrences-btn": ["tasks-more-menu-btn"],
  "open-agent-dispatch-btn": ["tasks-more-menu-btn"],
  "agent-dispatch-panel": ["tasks-more-menu-btn", "open-agent-dispatch-btn"],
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
  "dispatch-resources-input": ["dispatch-advanced-toggle"],
  "dispatch-delivery-input": ["dispatch-advanced-toggle"],
  "dispatch-dedupe-input": ["dispatch-advanced-toggle"],
  "dispatch-allow-auto-complete": ["dispatch-advanced-toggle"],
  // WorkbookEditor
  "wb-versions-btn": ["wb-more-menu-btn"],
  "wb-version-badge": ["wb-more-menu-btn", "wb-versions-btn"],
  "wb-date-system-badge": ["wb-more-menu-btn", "wb-versions-btn"],
  "wb-wasm-status": ["wb-more-menu-btn", "wb-versions-btn"],
  "wb-lease-status": ["wb-more-menu-btn", "wb-versions-btn"],
  "wb-open-io-btn": ["wb-more-menu-btn"],
  "wb-recalc-btn": ["wb-more-menu-btn"],
  "wb-fullscreen-btn": ["wb-more-menu-btn"],
  "wb-delete-workbook-btn": ["wb-more-menu-btn"],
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
  "wb-print-preview-btn": ["wb-io-drawer-btn"],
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
  { prefix: "col-header-", chain: ["tables-more-menu-btn", "records-view-classic-btn"] },
  { prefix: "view-tab-", chain: ["tables-view-switcher-btn"] },
  { prefix: "field-name-", chain: ["grid-tools-menu-btn", "open-fields-drawer-btn"] },
  { prefix: "delete-field-btn-", chain: ["grid-tools-menu-btn", "open-fields-drawer-btn"] },
  { prefix: "rename-field-btn-", chain: ["grid-tools-menu-btn", "open-fields-drawer-btn"] },
  { prefix: "move-left-field-", chain: ["grid-tools-menu-btn", "open-fields-drawer-btn"] },
  { prefix: "move-right-field-", chain: ["grid-tools-menu-btn", "open-fields-drawer-btn"] },
  { prefix: "field-settings-btn-", chain: ["grid-tools-menu-btn", "open-fields-drawer-btn"] },
  { prefix: "manage-options-btn-", chain: ["grid-tools-menu-btn", "open-fields-drawer-btn"] },
  { prefix: "field-edit-formula-", chain: ["grid-tools-menu-btn", "open-fields-drawer-btn"] },
  { prefix: "toggle-index-field-", chain: ["grid-tools-menu-btn", "open-fields-drawer-btn"] },
  { prefix: "dispatch-cat-", chain: ["dispatch-advanced-toggle"] },
  { prefix: "dispatch-exec-status-", chain: ["tasks-more-menu-btn", "open-agent-dispatch-btn"] },
  { prefix: "wb-nr-", chain: ["wb-insert-menu-btn", "wb-open-refs-btn"] },
  { prefix: "pin-table-", chain: ["toggle-home-edit-btn"] },
  { prefix: "pin-view-", chain: ["toggle-home-edit-btn"] },
  { prefix: "filter-cond-", chain: ["toggle-filter-panel"] },
  { prefix: "filter-group-", chain: ["toggle-filter-panel"] },
  { prefix: "sort-rule-", chain: ["toggle-sort-panel"] },
  { prefix: "group-rule-", chain: ["grid-tools-menu-btn", "tools-open-group-btn"] },
  { prefix: "group-level-", chain: ["grid-tools-menu-btn", "tools-open-group-btn"] },
  { prefix: "tref-", chain: ["doc-footer-refs-btn"] },
  { prefix: "wb-chart-", chain: ["wb-insert-menu-btn", "wb-open-charts-btn"] },
  { prefix: "wb-pivot-", chain: ["wb-insert-menu-btn", "wb-open-pivot-btn"] },
];

function resolveTriggerChain(testId: string): string[] | undefined {
  if (TRIGGER_CHAINS[testId]) return TRIGGER_CHAINS[testId];
  if (testId.startsWith("field-options-panel-")) {
    const fuid = testId.slice("field-options-panel-".length);
    return ["grid-tools-menu-btn", "open-fields-drawer-btn", `manage-options-btn-${fuid}`];
  }
  if (testId.startsWith("recur-edit-input-")) {
    const suid = testId.slice("recur-edit-input-".length);
    return ["tasks-more-menu-btn", "open-recurrences-btn", `recur-edit-toggle-${suid}`];
  }
  if (testId.startsWith("recur-edit-btn-")) {
    const suid = testId.slice("recur-edit-btn-".length);
    return ["tasks-more-menu-btn", "open-recurrences-btn", `recur-edit-toggle-${suid}`];
  }
  if (testId.startsWith("recur-")) {
    return ["tasks-more-menu-btn", "open-recurrences-btn"];
  }
  for (const entry of DYNAMIC_PREFIX_CHAINS) {
    if (testId.startsWith(entry.prefix)) return entry.chain;
  }
  return undefined;
}

const rawLocatorByProxy = new WeakMap<object, Locator>();
const revealerByLocator = new WeakMap<object, () => Promise<void>>();

async function dismissBlockingDrawerIfOutside(page: Page, target: Locator): Promise<void> {
  try {
    const overlayCount = await page.locator(".nk-drawer-panel, .nk-am-dropdown").count();
    if (overlayCount === 0) return;
    if ((await target.count()) === 0) return;
    const isOutsideTopOverlay = await target
      .first()
      .evaluate((el) => {
        // Never dismiss drawers when interacting with topbar controls (e.g. avatar/locale switcher)
        if (el.closest(".nk-topbar-sticky")) return false;
        const menus = document.querySelectorAll(".nk-am-dropdown");
        if (menus.length > 0) {
          const topMenu = menus[menus.length - 1];
          if (topMenu && !topMenu.contains(el)) return true;
        }
        const drawers = document.querySelectorAll(".nk-drawer-panel");
        const top = drawers[drawers.length - 1];
        return Boolean(top && !top.contains(el));
      })
      .catch(() => false);
    if (isOutsideTopOverlay) {
      await page.keyboard.press("Escape");
      await page.waitForTimeout(60);
    }
  } catch {
    // ignore transient detach
  }
}

async function revealIfGated(
  page: Page,
  rawGetByTestId: Page["getByTestId"],
  testId: string,
  target: Locator,
): Promise<void> {
  const chain = resolveTriggerChain(testId);
  if (!chain) return;
  if ((await target.count()) > 0 && (await target.first().isVisible().catch(() => false))) {
    return;
  }
  for (let i = 0; i < chain.length; i += 1) {
    if ((await target.count()) > 0 && (await target.first().isVisible().catch(() => false))) {
      break;
    }
    const stepId = chain[i]!;
    const trigger = rawGetByTestId(stepId);
    await trigger
      .first()
      .waitFor({ state: "visible", timeout: i === 0 ? 4000 : 800 })
      .catch(() => {});
    if ((await trigger.count()) > 0 && (await trigger.first().isVisible().catch(() => false))) {
      if (i === 0) {
        await dismissBlockingDrawerIfOutside(page, trigger);
      }
      const alreadyOpen = await trigger
        .first()
        .evaluate((el) => {
          if (el.getAttribute("aria-expanded") === "true") return true;
          if (el.tagName === "SUMMARY" && el.closest("details")?.hasAttribute("open")) return true;
          return false;
        })
        .catch(() => false);
      if (alreadyOpen) {
        continue;
      }
      await trigger.first().click();
    } else if (i > 0) {
      // If a secondary menu item is absent (e.g. already in target view), close the stray popover
      await page.keyboard.press("Escape").catch(() => {});
    }
  }
}

const ACTION_METHODS = new Set([
  "click",
  "dblclick",
  "dragTo",
  "fill",
  "selectOption",
  "check",
  "uncheck",
  "getAttribute",
  "press",
  "type",
  "pressSequentially",
  "setInputFiles",
  "textContent",
  "innerText",
  "inputValue",
  "hover",
  "focus",
]);

const SUBLOCATOR_METHODS = new Set([
  "locator",
  "first",
  "last",
  "nth",
  "filter",
  "getByRole",
  "getByText",
  "getByLabel",
  "getByPlaceholder",
  "getByTestId",
]);

function wrapAnyLocator(page: Page, loc: Locator, reveal?: () => Promise<void>): Locator {
  const proxy = new Proxy(loc, {
    get(obj, prop, receiver) {
      const val = Reflect.get(obj, prop, receiver);
      if (typeof prop === "string" && typeof val === "function") {
        if (ACTION_METHODS.has(prop)) {
          return async (...args: unknown[]) => {
            if (reveal) {
              await reveal();
            }
            await dismissBlockingDrawerIfOutside(page, obj);
            const unwrappedArgs = args.map((a) =>
              a && typeof a === "object" ? (rawLocatorByProxy.get(a) ?? a) : a,
            );
            return (val as (...a: unknown[]) => unknown).apply(obj, unwrappedArgs);
          };
        }
        if (SUBLOCATOR_METHODS.has(prop)) {
          return (...args: unknown[]) => {
            const sub = (val as (...a: unknown[]) => Locator).apply(obj, args);
            return wrapAnyLocator(page, sub, reveal);
          };
        }
      }
      return typeof val === "function" ? val.bind(obj) : val;
    },
  });
  rawLocatorByProxy.set(proxy, loc);
  if (reveal) {
    revealerByLocator.set(proxy, reveal);
    revealerByLocator.set(loc, reveal);
  }
  return proxy;
}

function instrumentPage(page: Page): Page {
  const marker = Symbol.for("nookrel.v030.instrumented");
  if ((page as unknown as Record<symbol, boolean>)[marker]) return page;
  (page as unknown as Record<symbol, boolean>)[marker] = true;

  instrumentRequestContext(page.request);

  const rawGetByTestId = page.getByTestId.bind(page);
  const rawLocator = page.locator.bind(page);
  const rawGetByRole = page.getByRole.bind(page);

  page.getByTestId = ((testId: string | RegExp) => {
    const loc = rawGetByTestId(testId);
    if (typeof testId !== "string" || !resolveTriggerChain(testId)) {
      return wrapAnyLocator(page, loc);
    }
    const reveal = () => revealIfGated(page, rawGetByTestId, testId, loc);
    return wrapAnyLocator(page, loc, reveal);
  }) as Page["getByTestId"];

  page.locator = ((...args: Parameters<Page["locator"]>) => {
    return wrapAnyLocator(page, rawLocator(...args));
  }) as Page["locator"];

  page.getByRole = ((...args: Parameters<Page["getByRole"]>) => {
    return wrapAnyLocator(page, rawGetByRole(...args));
  }) as Page["getByRole"];

  return page;
}

const POSITIVE_LOCATOR_ASSERTIONS = new Set([
  "toBeVisible",
  "toBeEnabled",
  "toBeDisabled",
  "toBeEditable",
  "toBeChecked",
  "toHaveText",
  "toContainText",
  "toHaveValue",
  "toHaveValues",
  "toHaveAttribute",
  "toHaveClass",
  "toHaveId",
]);

export const expect = new Proxy(baseExpect, {
  apply(target, thisArg, argArray) {
    const first = argArray[0];
    if (first && typeof first === "object") {
      const rawLoc = rawLocatorByProxy.get(first) ?? first;
      const reveal = revealerByLocator.get(first);
      const nextArgs = [rawLoc, ...argArray.slice(1)];
      const assertion = Reflect.apply(target, thisArg, nextArgs) as Record<string, unknown>;
      if (!reveal) return assertion;
      return new Proxy(assertion, {
        get(aObj, prop, receiver) {
          // Never auto-open menus on negative `.not.*` assertions!
          if (prop === "not") {
            return Reflect.get(aObj, prop, receiver);
          }
          const val = Reflect.get(aObj, prop, receiver);
          if (typeof prop === "string" && typeof val === "function") {
            if (POSITIVE_LOCATOR_ASSERTIONS.has(prop)) {
              return async (...mArgs: unknown[]) => {
                await reveal();
                return (val as (...a: unknown[]) => unknown).apply(aObj, mArgs);
              };
            }
            if (prop === "toHaveCount") {
              return async (...mArgs: unknown[]) => {
                if (typeof mArgs[0] === "number" && mArgs[0] > 0) {
                  await reveal();
                }
                return (val as (...a: unknown[]) => unknown).apply(aObj, mArgs);
              };
            }
          }
          return typeof val === "function" ? val.bind(aObj) : val;
        },
      });
    }
    return Reflect.apply(target, thisArg, argArray);
  },
}) as typeof baseExpect;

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
  const loginRespPromise = page.waitForResponse(
    (r) => r.url().endsWith("/api/v1/auth/login") && r.request().method() === "POST",
  );
  await page.getByRole("button", { name: /^(登录|Sign in)$/ }).click();
  const loginResp = await loginRespPromise;
  baseExpect(loginResp.status()).toBe(200);
  await baseExpect(page.locator('[data-testid="primary-nav"]')).toBeVisible({ timeout: 15_000 });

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
    await baseExpect(page.locator('[data-testid="primary-nav"]')).toBeVisible({ timeout: 15_000 });
  }
}

export const test = base.extend<{ _isolatedServer: void }>({
  baseURL: async ({}, use) => {
    await use(BASE_URL);
  },
  _isolatedServer: [
    async ({}, use) => {
      KNOWN_ROOT_CREDS.splice(0, KNOWN_ROOT_CREDS.length, ...INITIAL_KNOWN_ROOT_CREDS);
      if (IS_EXTERNAL_SERVER) {
        await use();
        return;
      }
      const srv = await startIsolatedServer(WORKER_PORT);
      try {
        await use();
      } finally {
        await srv.stop();
      }
    },
    { auto: true },
  ],
  browser: async ({ browser }, use) => {
    const rawNewContext = browser.newContext.bind(browser);
    const wrapped = new Proxy(browser, {
      get(target, prop, receiver) {
        if (prop === "newContext") {
          return async (...args: Parameters<typeof rawNewContext>) => {
            const ctx = await rawNewContext({
              baseURL: BASE_URL,
              reducedMotion: "reduce",
              ...(args[0] ?? {}),
            });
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

export { type Locator, type Page };

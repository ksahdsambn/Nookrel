import { test, expect, ensureUserAndLoginUi } from "./support/v030";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const isLiveBackend = Boolean(process.env.NOOKREL_E2E_BASE_URL);
const initToken = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

async function runAxe(page: import("@playwright/test").Page) {
  await page.addScriptTag({ content: axeSource });
  const results = await page.evaluate(async () => {
    // @ts-expect-error axe injected globally
    return await window.axe.run();
  });
  expect(results.violations, JSON.stringify(results.violations)).toEqual([]);
}

test.describe("T041 Kanban board & Calendar drag-drop views, rollback on failure & viewer read-only", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("shares task across 3 views, drags status & date with failure rollback, and blocks viewer writes", async ({
    browser,
  }) => {
    const ownerCtx = await browser.newContext();
    const page = await ownerCtx.newPage();

    await ensureUserAndLoginUi(page, {
      initToken,
      teamName: "Views Team",
      username: "vw_owner",
      password: "ViewsOwnerPass!2026",
      locale: "zh-CN",
    });

    const suf = Date.now().toString(36).slice(-4);
    const origin = new URL(page.url()).origin;
    const statusJson = await (await page.request.get("/api/v1/auth/status")).json();
    const csrf = statusJson.csrf_token as string;

    await page.getByTestId("open-create-project-modal").click();
    await page.getByTestId("new-project-name").fill(`T041 Views ${suf}`);
    await page.getByTestId("create-project-submit").click();
    await expect(page.getByTestId("projects-info")).toBeVisible();

    const listJson = await (await page.request.get("/api/v1/projects")).json();
    const puid = listJson.projects.find((p: { name: string }) => p.name === `T041 Views ${suf}`)
      .project_uid as string;

    // Create viewer user and add to project as viewer
    const viewerName = `vw_viewer_${suf}`;
    const uResp = await page.request.post("/api/v1/auth/admin/users", {
      headers: { "x-csrf-token": csrf, origin },
      data: { username: viewerName, password: "ViewerPass!2026" },
    });
    expect(uResp.status()).toBe(201);
    const viewerUid = ((await uResp.json()) as { user_uid: string }).user_uid;

    const mResp = await page.request.post(`/api/v1/projects/${puid}/members`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { subject_uid: viewerUid, subject_kind: "human", role: "viewer" },
    });
    expect(mResp.status()).toBe(200);

    // Navigate to project tasks and create task in the current calendar month
    await page.goto(`/projects/${puid}/tasks`);
    await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 10000 });

    const now = new Date();
    const ym = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}`;
    const startIso = `${ym}-10`;
    const dueIso = `${ym}-15`;
    const movedIso = `${ym}-18`;
    const invalidIso = `${ym}-05`;

    await page.getByTestId("quick-add-ungrouped-trigger").click();
    await page.getByTestId("quick-add-ungrouped-title").fill("Shared View Task");
    await page.getByTestId("quick-add-ungrouped-due").fill(dueIso);
    await page.getByTestId("quick-add-ungrouped-submit").click();
    await expect(page.getByTestId("tasks-list")).toContainText("Shared View Task");

    // Set start_date via TaskDetailDrawer
    await page.locator('[data-testid^="task-row-"]', { hasText: "Shared View Task" }).click();
    await expect(page.getByTestId("task-detail-panel")).toBeVisible();
    await page.getByTestId("task-more-props-toggle").click();
    await page.getByTestId("edit-task-start").fill(startIso);
    await expect(page.getByTestId("tasks-info")).toBeVisible();
    await page.keyboard.press("Escape");

    const wsJson = await (await page.request.get(`/api/v1/projects/${puid}/tasks/workspace`)).json();
    const tuid = wsJson.tasks[0].task_uid as string;

    // 1. Switch to Board view: drag todo -> in_progress (succeeds)
    await page.getByTestId("view-tab-board").click();
    await expect(page.getByTestId("board-col-todo")).toContainText("Shared View Task");
    await page.getByTestId(`board-card-${tuid}`).dragTo(page.getByTestId("board-col-in_progress"));
    await expect(page.getByTestId("board-col-in_progress")).toContainText("Shared View Task");

    // 2. Drag in_progress -> blocked (no reason -> backend rejects -> MUST revert back to in_progress!)
    await page.getByTestId(`board-card-${tuid}`).dragTo(page.getByTestId("board-col-blocked"));
    await expect(page.getByTestId("tasks-error")).toBeVisible();
    await expect(page.getByTestId("board-col-in_progress")).toContainText("Shared View Task");
    await expect(page.getByTestId("board-col-blocked")).not.toContainText("Shared View Task");

    await runAxe(page);

    // 3. Switch to Calendar view: task on dueIso -> drag to movedIso (succeeds)
    await page.getByTestId("view-tab-calendar").click();
    await expect(page.getByTestId(`cal-cell-${dueIso}`)).toContainText("Shared View Task");
    await page.getByTestId(`cal-cell-${movedIso}`).scrollIntoViewIfNeeded();
    await page.getByTestId(`cal-task-${tuid}`).dragTo(page.getByTestId(`cal-cell-${movedIso}`));
    await expect(page.getByTestId(`cal-cell-${movedIso}`)).toContainText("Shared View Task");

    // 4. Drag movedIso -> invalidIso (before start_date -> backend rejects -> MUST revert to movedIso!)
    await page.getByTestId(`cal-cell-${invalidIso}`).scrollIntoViewIfNeeded();
    await page.getByTestId(`cal-task-${tuid}`).dragTo(page.getByTestId(`cal-cell-${invalidIso}`));
    await expect(page.getByTestId("tasks-error")).toBeVisible();
    await expect(page.getByTestId(`cal-cell-${movedIso}`)).toContainText("Shared View Task");
    await expect(page.getByTestId(`cal-cell-${invalidIso}`)).not.toContainText("Shared View Task");

    await runAxe(page);
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await runAxe(page);

    // Verify List view reflects exact same status (in_progress indicator) and due date (movedIso)
    await page.getByTestId("view-tab-list").click();
    await expect(page.getByTestId(`task-row-${tuid}`).locator(".tr-check-circle.is-progress")).toBeVisible();
    await expect(page.getByTestId(`task-row-${tuid}`).locator(`.tr-due-pill[title="${movedIso}"]`)).toBeVisible();

    // 5. Viewer context: sees same task across 3 views, cannot drag or write (403)
    const viewerCtx = await browser.newContext();
    const vPage = await viewerCtx.newPage();
    await vPage.goto("/");
    await vPage.fill("#nk-login-id", viewerName);
    await vPage.fill("#nk-login-pwd", "ViewerPass!2026");
    await vPage.getByRole("button", { name: /^(登录|Sign in)$/ }).click();
    await expect(vPage).toHaveURL(/\/projects$/);

    await vPage.goto(`/projects/${puid}/tasks`);
    await expect(vPage.getByTestId("tasks-workspace")).toBeVisible({ timeout: 10000 });
    await vPage.getByTestId("view-tab-board").click();
    await expect(vPage.getByTestId("board-col-in_progress")).toContainText("Shared View Task");
    await expect(vPage.getByTestId(`board-card-${tuid}`)).toHaveAttribute("draggable", "false");

    const vStatus = await (await vPage.request.get("/api/v1/auth/status")).json();
    const vWrite = await vPage.request.post(`/api/v1/projects/${puid}/tasks/${tuid}/status`, {
      headers: { "x-csrf-token": vStatus.csrf_token as string, origin },
      data: { status: "done" },
    });
    expect(vWrite.status()).toBe(403);

    await viewerCtx.close();
    await ownerCtx.close();
  });
});

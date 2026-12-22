import { test, expect } from "@playwright/test";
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

    await page.goto("/");
    await page.fill("#nk-setup-token", initToken);
    await page.fill("#nk-setup-team", "Views Team");
    await page.fill("#nk-setup-user", "vw_owner");
    await page.fill("#nk-setup-pwd", "ViewsOwnerPass!2026");
    await page.getByRole("button", { name: "完成初始化" }).click();
    await page.getByRole("button", { name: "前往登录" }).click();

    await page.fill("#nk-login-id", "vw_owner");
    await page.fill("#nk-login-pwd", "ViewsOwnerPass!2026");
    await page.getByRole("button", { name: "登录" }).click();
    await expect(page).toHaveURL(/\/projects$/);

    // Get CSRF token & origin for API helper setup of viewer user
    const origin = new URL(page.url()).origin;
    const statusJson = await (await page.request.get("/api/v1/auth/status")).json();
    const csrf = statusJson.csrf_token as string;

    await page.getByTestId("open-create-project-modal").click();
    await page.getByTestId("new-project-name").fill("T041 Views Project");
    await page.getByTestId("create-project-submit").click();
    await expect(page.getByTestId("projects-info")).toBeVisible();

    const listJson = await (await page.request.get("/api/v1/projects")).json();
    const puid = listJson.projects[0].project_uid as string;

    // Create viewer user and add to project as viewer
    const uResp = await page.request.post("/api/v1/auth/admin/users", {
      headers: { "x-csrf-token": csrf, origin },
      data: { username: "vw_viewer", password: "ViewerPass!2026" },
    });
    expect(uResp.status()).toBe(201);
    const uJson = await uResp.json();
    const viewerUid = uJson.user_uid as string;

    const mResp = await page.request.post(`/api/v1/projects/${puid}/members`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { subject_uid: viewerUid, subject_kind: "human", role: "viewer" },
    });
    expect(mResp.status()).toBe(200);

    // Navigate to project tasks
    await page.goto(`/projects/${puid}/tasks`);
    await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 10000 });

    // Create task with start_date=2026-12-10, due_date=2026-12-15
    await page.getByTestId("new-task-title").fill("Shared View Task");
    await page.getByTestId("new-task-start").fill("2026-12-10");
    await page.getByTestId("new-task-due").fill("2026-12-15");
    await page.getByTestId("create-task-btn").click();
    await expect(page.getByTestId("tasks-list")).toContainText("Shared View Task");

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

    // Axe-core on Board view (zh-CN)
    await runAxe(page);

    // 3. Switch to Calendar view: task on 2026-12-15 -> drag to 2026-12-18 (succeeds)
    await page.getByTestId("view-tab-calendar").click();
    await expect(page.getByTestId("cal-cell-2026-12-15")).toContainText("Shared View Task");
    await page.getByTestId(`cal-task-${tuid}`).dragTo(page.getByTestId("cal-cell-2026-12-18"));
    await expect(page.getByTestId("cal-cell-2026-12-18")).toContainText("Shared View Task");

    // 4. Drag 2026-12-18 -> 2026-12-05 (before start_date 2026-12-10 -> backend rejects -> MUST revert to 2026-12-18!)
    await page.getByTestId(`cal-task-${tuid}`).dragTo(page.getByTestId("cal-cell-2026-12-05"));
    await expect(page.getByTestId("tasks-error")).toBeVisible();
    await expect(page.getByTestId("cal-cell-2026-12-18")).toContainText("Shared View Task");
    await expect(page.getByTestId("cal-cell-2026-12-05")).not.toContainText("Shared View Task");

    // Axe-core on Calendar view (zh-CN + en)
    await runAxe(page);
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await runAxe(page);

    // Verify List view reflects exact same status (In progress) and date (2026-12-18)
    await page.getByTestId("view-tab-list").click();
    await expect(page.getByTestId(`task-row-${tuid}`)).toContainText("In progress");
    await expect(page.getByTestId(`task-row-${tuid}`)).toContainText("2026-12-18");

    // 5. Viewer context: sees same task across 3 views, cannot drag or write (403)
    const viewerCtx = await browser.newContext();
    const vPage = await viewerCtx.newPage();
    await vPage.goto("/");
    await vPage.fill("#nk-login-id", "vw_viewer");
    await vPage.fill("#nk-login-pwd", "ViewerPass!2026");
    await vPage.getByRole("button", { name: "登录" }).click();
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

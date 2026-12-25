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

test.describe("T038 tasks core fields, subtasks, milestones, refresh persistence & bilingual a11y", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("creates list, milestone, full-field task, subtask, persists across reload & passes zh-CN/en a11y", async ({
    browser,
  }) => {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();

    await ensureUserAndLoginUi(page, {
      initToken,
      teamName: "Tasks Team",
      username: "task_owner",
      password: "TaskOwnerPass!2026",
      locale: "zh-CN",
    });

    const suf = Date.now().toString(36).slice(-4);
    await page.getByTestId("open-create-project-modal").click();
    await page.getByTestId("new-project-name").fill(`T038 Core ${suf}`);
    await page.getByTestId("create-project-submit").click();
    await expect(page.getByTestId("projects-info")).toBeVisible();

    const listJson = await (await page.request.get("/api/v1/projects")).json();
    const puid = listJson.projects.find((p: { name: string }) => p.name === `T038 Core ${suf}`)
      .project_uid as string;

    await page.goto(`/projects/${puid}/tasks`);
    await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 10000 });

    // Create task list via + New List Popover
    await page.getByTestId("open-create-list-btn").click();
    await page.getByTestId("new-list-name").fill("Sprint Alpha");
    await page.getByTestId("create-list-btn").click();
    await expect(page.locator(".tw-group-title", { hasText: "Sprint Alpha" })).toBeVisible();

    // Create milestone via TaskManageDrawer
    await page.getByTestId("tasks-more-menu-btn").click();
    await page.getByTestId("open-milestones-btn").click();
    await expect(page.getByTestId("task-manage-drawer")).toBeVisible();
    await page.getByTestId("new-milestone-title").fill("M1 Release");
    await page.getByTestId("new-milestone-due").fill("2026-12-31");
    await page.getByTestId("create-milestone-btn").click();
    await expect(page.getByTestId("milestones-list")).toContainText("M1 Release");
    await page.keyboard.press("Escape");

    // Create task in Sprint Alpha via TaskQuickAdd
    const wsBefore = await (await page.request.get(`/api/v1/projects/${puid}/tasks/workspace`)).json();
    const sprintListUid = wsBefore.lists.find((l: { name: string }) => l.name === "Sprint Alpha")
      .list_uid as string;

    await page.getByTestId(`quick-add-${sprintListUid}-trigger`).click();
    await page.getByTestId(`quick-add-${sprintListUid}-title`).fill("Implement Task Core");
    const assigneeSelect = page.getByTestId(`quick-add-${sprintListUid}-assignee`);
    const ownerOption = await assigneeSelect
      .locator("option", { hasText: "task_owner" })
      .getAttribute("value");
    expect(ownerOption).toBeTruthy();
    await assigneeSelect.selectOption(ownerOption!);
    await page.getByTestId(`quick-add-${sprintListUid}-due`).fill("2026-12-22");
    await page.getByTestId(`quick-add-${sprintListUid}-priority`).selectOption("urgent");
    await page.getByTestId(`quick-add-${sprintListUid}-submit`).click();
    await expect(page.getByTestId("tasks-list")).toContainText("Implement Task Core");

    // Open TaskDetailDrawer to edit full fields & add subtask
    await page.locator('[data-testid^="task-row-"]', { hasText: "Implement Task Core" }).click();
    await expect(page.getByTestId("task-detail-panel")).toBeVisible({ timeout: 10000 });

    await page.getByTestId("task-more-props-toggle").click();
    await page.getByTestId("edit-task-start").fill("2026-12-14");
    await page.getByTestId("edit-task-milestone").selectOption({ label: "M1 Release" });
    await page.getByTestId("edit-task-tags").fill("core, backend");
    await page.getByTestId("edit-task-desc").fill("Verify all T038 fields persist across reload");
    await page.getByTestId("save-task-btn").click();
    await expect(page.getByTestId("tasks-info")).toBeVisible();

    // Add subtask
    await page.getByTestId("new-subtask-title").fill("Verify subtask persistence");
    await page.getByTestId("add-subtask-btn").click();
    await expect(page.getByTestId("subtasks-list")).toContainText("Verify subtask persistence");

    // Reload and verify ALL fields persisted
    await page.goto(`/projects/${puid}/tasks`, { waitUntil: "networkidle" });
    await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 10000 });
    await page.locator('[data-testid^="task-row-"]', { hasText: "Implement Task Core" }).click();
    await expect(page.getByTestId("task-detail-panel")).toBeVisible();
    await expect(page.getByTestId("edit-task-title")).toHaveValue("Implement Task Core");
    await expect(page.getByTestId("edit-task-desc")).toHaveValue(
      "Verify all T038 fields persist across reload",
    );
    await expect(page.getByTestId("edit-task-priority")).toHaveValue("urgent");
    await expect(page.getByTestId("edit-task-due")).toHaveValue("2026-12-22");
    await page.getByTestId("task-more-props-toggle").click();
    await expect(page.getByTestId("edit-task-start")).toHaveValue("2026-12-14");
    await expect(page.getByTestId("edit-task-tags")).toHaveValue("backend, core");
    await expect(page.getByTestId("subtasks-list")).toContainText("Verify subtask persistence");

    await runAxe(page);

    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await runAxe(page);

    await ctx.close();
  });
});

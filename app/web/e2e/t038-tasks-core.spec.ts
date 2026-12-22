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

test.describe("T038 tasks core fields, subtasks, milestones, refresh persistence & bilingual a11y", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("creates list, milestone, full-field task, subtask, persists across reload & passes zh-CN/en a11y", async ({
    browser,
  }) => {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();

    await page.goto("/");
    await page.fill("#nk-setup-token", initToken);
    await page.fill("#nk-setup-team", "Tasks Team");
    await page.fill("#nk-setup-user", "task_owner");
    await page.fill("#nk-setup-pwd", "TaskOwnerPass!2026");
    await page.getByRole("button", { name: "完成初始化" }).click();
    await page.getByRole("button", { name: "前往登录" }).click();

    await page.fill("#nk-login-id", "task_owner");
    await page.fill("#nk-login-pwd", "TaskOwnerPass!2026");
    await page.getByRole("button", { name: "登录" }).click();
    await expect(page).toHaveURL(/\/projects$/);

    await page.getByTestId("open-create-project-modal").click();
    await page.getByTestId("new-project-name").fill("T038 Core Project");
    await page.getByTestId("create-project-submit").click();
    await expect(page.getByTestId("projects-info")).toBeVisible();

    const listJson = await (await page.request.get("/api/v1/projects")).json();
    const puid = listJson.projects[0].project_uid;

    // Navigate directly to /projects/{puid}/tasks
    await page.goto(`/projects/${puid}/tasks`);
    await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 10000 });

    // Create task list & milestone
    await page.getByTestId("new-list-name").fill("Sprint Alpha");
    await page.getByTestId("create-list-btn").click();
    await expect(page.getByRole("button", { name: "Sprint Alpha" })).toBeVisible();

    await page.getByTestId("new-milestone-title").fill("M1 Release");
    await page.getByTestId("new-milestone-due").fill("2026-12-31");
    await page.getByTestId("create-milestone-btn").click();
    await expect(page.getByTestId("milestones-list")).toContainText("M1 Release");

    // Create full-field task
    await page.getByTestId("new-task-title").fill("Implement Task Core");
    await page.getByTestId("new-task-desc").fill("Verify all T038 fields persist across reload");
    await page.getByTestId("new-task-list").selectOption({ label: "Sprint Alpha" });
    await page.getByTestId("new-task-milestone").selectOption({ label: "M1 Release" });
    await page.getByTestId("new-task-priority").selectOption("urgent");
    const assigneeSelect = page.getByTestId("new-task-assignee");
    const ownerOption = await assigneeSelect.locator("option", { hasText: "task_owner" }).getAttribute("value");
    expect(ownerOption).toBeTruthy();
    await assigneeSelect.selectOption(ownerOption!);
    await page.getByTestId("new-task-start").fill("2026-12-14");
    await page.getByTestId("new-task-due").fill("2026-12-22");
    await page.getByTestId("new-task-tags").fill("core, backend");
    await page.getByTestId("create-task-btn").click();

    await expect(page.getByTestId("task-detail-panel")).toBeVisible({ timeout: 10000 });

    // Add subtask
    await page.getByTestId("new-subtask-title").fill("Verify subtask persistence");
    await page.getByTestId("add-subtask-btn").click();
    await expect(page.getByTestId("subtasks-list")).toContainText("Verify subtask persistence");

    // Reload and verify ALL fields persisted
    await page.reload({ waitUntil: "networkidle" });
    await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 10000 });
    await page.getByRole("button", { name: "Implement Task Core" }).click();
    await expect(page.getByTestId("task-detail-panel")).toBeVisible();
    await expect(page.getByTestId("edit-task-title")).toHaveValue("Implement Task Core");
    await expect(page.getByTestId("edit-task-desc")).toHaveValue("Verify all T038 fields persist across reload");
    await expect(page.getByTestId("edit-task-priority")).toHaveValue("urgent");
    await expect(page.getByTestId("edit-task-start")).toHaveValue("2026-12-14");
    await expect(page.getByTestId("edit-task-due")).toHaveValue("2026-12-22");
    await expect(page.getByTestId("edit-task-tags")).toHaveValue("backend, core");
    await expect(page.getByTestId("subtasks-list")).toContainText("Verify subtask persistence");

    // Accessibility in zh-CN
    await runAxe(page);

    // Switch to English and check accessibility
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await runAxe(page);

    await ctx.close();
  });
});

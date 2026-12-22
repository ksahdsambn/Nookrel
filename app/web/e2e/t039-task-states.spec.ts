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

test.describe("T039 task states, block/unblock, reopen, cancel/restore & dependencies", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("verifies all 4 states, blocked reason/next step, unblock restore, reopen, cancel/restore & predecessor warning", async ({
    browser,
  }) => {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();

    await page.goto("/");
    await page.fill("#nk-setup-token", initToken);
    await page.fill("#nk-setup-team", "States Team");
    await page.fill("#nk-setup-user", "st_owner");
    await page.fill("#nk-setup-pwd", "StateOwnerPass!2026");
    await page.getByRole("button", { name: "完成初始化" }).click();
    await page.getByRole("button", { name: "前往登录" }).click();

    await page.fill("#nk-login-id", "st_owner");
    await page.fill("#nk-login-pwd", "StateOwnerPass!2026");
    await page.getByRole("button", { name: "登录" }).click();
    await expect(page).toHaveURL(/\/projects$/);

    await page.getByTestId("open-create-project-modal").click();
    await page.getByTestId("new-project-name").fill("T039 States Project");
    await page.getByTestId("create-project-submit").click();
    await expect(page.getByTestId("projects-info")).toBeVisible();

    const listJson = await (await page.request.get("/api/v1/projects")).json();
    const puid = listJson.projects[0].project_uid;
    await page.goto(`/projects/${puid}/tasks`);
    await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 10000 });

    // Create Task A (with past due date) and Task B
    await page.getByTestId("new-task-title").fill("Predecessor A");
    await page.getByTestId("new-task-due").fill("2020-01-01");
    await page.getByTestId("create-task-btn").click();
    await expect(page.getByTestId("task-detail-panel")).toBeVisible();

    await page.getByTestId("new-task-title").fill("Dependent B");
    await page.getByTestId("create-task-btn").click();
    await expect(page.getByTestId("task-detail-panel")).toContainText("Dependent B");

    // Add dependency: B depends on A -> incomplete predecessor warning appears
    const depSelect = page.getByTestId("dep-select");
    const optA = await depSelect.locator("option", { hasText: "Predecessor A" }).getAttribute("value");
    expect(optA).toBeTruthy();
    await depSelect.selectOption(optA!);
    await page.getByTestId("add-dep-btn").click();
    await expect(page.getByTestId("incomplete-pred-warning")).toBeVisible();

    // Switch to Task A: todo -> in_progress -> blocked (missing reason rejected) -> blocked (valid) -> unblock (in_progress)
    await page.getByRole("button", { name: "Predecessor A" }).click();
    await page.getByTestId("btn-start-task").click();
    await expect(page.getByTestId("task-detail-status")).toHaveText("进行中");

    // Attempt block without reason -> error alert shown
    await page.getByTestId("btn-block-task").click();
    await expect(page.getByTestId("tasks-error")).toBeVisible();

    // Fill reason & next step -> blocked
    await page.getByTestId("block-reason-input").fill("Waiting on API");
    await page.getByTestId("block-next-step-input").fill("Confirm schema");
    await page.getByTestId("btn-block-task").click();
    await expect(page.getByTestId("task-detail-status")).toHaveText("已阻塞");
    await expect(page.getByTestId("blocked-detail-text")).toContainText("Waiting on API");

    // Unblock -> restores in_progress
    await page.getByTestId("btn-unblock-task").click();
    await expect(page.getByTestId("task-detail-status")).toHaveText("进行中");

    // Complete -> done -> reopen -> todo
    await page.getByTestId("btn-complete-task").click();
    await expect(page.getByTestId("task-detail-status")).toHaveText("已完成");
    await page.getByTestId("btn-reopen-task").click();
    await expect(page.getByTestId("task-detail-status")).toHaveText("待处理");

    // Cancel -> keeps status=todo + shows cancelled badge -> restore shows overdue warning
    await page.getByTestId("btn-cancel-task").click();
    await expect(page.getByTestId("task-detail-cancelled")).toBeVisible();
    await page.getByTestId("btn-restore-task").click();
    await expect(page.getByTestId("restore-warnings")).toBeVisible();

    // zh-CN & en axe-core 0 violations
    await runAxe(page);
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await runAxe(page);

    await ctx.close();
  });
});

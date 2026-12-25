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

test.describe("T039 task states, block/unblock, reopen, cancel/restore & dependencies", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("verifies all 4 states, blocked reason/next step, unblock restore, reopen, cancel/restore & predecessor warning", async ({
    browser,
  }) => {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();

    await ensureUserAndLoginUi(page, {
      initToken,
      teamName: "States Team",
      username: "st_owner",
      password: "StateOwnerPass!2026",
      locale: "zh-CN",
    });

    const suf = Date.now().toString(36).slice(-4);
    await page.getByTestId("open-create-project-modal").click();
    await page.getByTestId("new-project-name").fill(`T039 States ${suf}`);
    await page.getByTestId("create-project-submit").click();
    await expect(page.getByTestId("projects-info")).toBeVisible();

    const listJson = await (await page.request.get("/api/v1/projects")).json();
    const puid = listJson.projects.find((p: { name: string }) => p.name === `T039 States ${suf}`)
      .project_uid as string;
    await page.goto(`/projects/${puid}/tasks`);
    await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 10000 });

    // Create Task A (with past due date) and Task B via TaskQuickAdd
    await page.getByTestId("quick-add-ungrouped-trigger").click();
    await page.getByTestId("quick-add-ungrouped-title").fill("Predecessor A");
    await page.getByTestId("quick-add-ungrouped-due").fill("2020-01-01");
    await page.getByTestId("quick-add-ungrouped-submit").click();
    await expect(page.getByTestId("tasks-list")).toContainText("Predecessor A");

    await page.getByTestId("quick-add-ungrouped-title").fill("Dependent B");
    await page.getByTestId("quick-add-ungrouped-due").fill("");
    await page.getByTestId("quick-add-ungrouped-submit").click();
    await expect(page.getByTestId("tasks-list")).toContainText("Dependent B");

    // Open Dependent B detail drawer and add dependency on Predecessor A
    await page.locator('[data-testid^="task-row-"]', { hasText: "Dependent B" }).click();
    await expect(page.getByTestId("task-detail-panel")).toBeVisible();
    await page.getByTestId("task-more-props-toggle").click();
    const depSelect = page.getByTestId("dep-select");
    const optA = await depSelect.locator("option", { hasText: "Predecessor A" }).getAttribute("value");
    expect(optA).toBeTruthy();
    await depSelect.selectOption(optA!);
    await page.getByTestId("add-dep-btn").click();
    await expect(page.getByTestId("incomplete-pred-warning")).toBeVisible();

    // Switch to Predecessor A: todo -> in_progress -> blocked -> unblock -> done -> reopen -> cancel -> restore
    await page.keyboard.press("Escape");
    await page.locator('[data-testid^="task-row-"]', { hasText: "Predecessor A" }).click();
    await expect(page.getByTestId("task-detail-panel")).toBeVisible();

    await page.getByTestId("task-detail-more-btn").click();
    await page.getByTestId("btn-start-task").click();
    await expect(page.getByTestId("task-detail-status")).toHaveText("进行中");

    await page.getByTestId("task-detail-more-btn").click();
    await page.getByTestId("btn-open-block-form").click();
    await page.getByTestId("btn-block-task").click();
    await expect(page.getByTestId("tasks-error")).toBeVisible();

    await page.getByTestId("block-reason-input").fill("Waiting on API");
    await page.getByTestId("block-next-step-input").fill("Confirm schema");
    await page.getByTestId("btn-block-task").click();
    await expect(page.getByTestId("task-detail-status")).toHaveText("已阻塞");
    await expect(page.getByTestId("blocked-detail-text")).toContainText("Waiting on API");

    await page.getByTestId("task-detail-more-btn").click();
    await page.getByTestId("btn-unblock-task").click();
    await expect(page.getByTestId("task-detail-status")).toHaveText("进行中");

    await page.getByTestId("task-detail-more-btn").click();
    await page.getByTestId("btn-complete-task").click();
    await expect(page.getByTestId("task-detail-status")).toHaveText("已完成");

    await page.getByTestId("task-detail-more-btn").click();
    await page.getByTestId("btn-reopen-task").click();
    await expect(page.getByTestId("task-detail-status")).toHaveText("待处理");

    await page.getByTestId("task-detail-more-btn").click();
    await page.getByTestId("btn-cancel-task").click();
    await expect(page.getByTestId("task-detail-cancelled")).toBeVisible();

    await page.getByTestId("task-detail-more-btn").click();
    await page.getByTestId("btn-restore-task").click();
    await expect(page.getByTestId("restore-warnings")).toBeVisible();

    await runAxe(page);
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await runAxe(page);

    await ctx.close();
  });
});

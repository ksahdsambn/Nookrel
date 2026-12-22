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

test.describe("T042 recurring tasks: month-end, skip once, edit following preserves history, end series", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("creates month-end series, skips Feb 28 -> Mar 31, updates following without changing history, ends series & passes zh-CN/en a11y", async ({
    browser,
  }) => {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();

    await page.goto("/");
    await page.fill("#nk-setup-token", initToken);
    await page.fill("#nk-setup-team", "Recur Team");
    await page.fill("#nk-setup-user", "rec_owner");
    await page.fill("#nk-setup-pwd", "RecurOwnerPass!2026");
    await page.getByRole("button", { name: "完成初始化" }).click();
    await page.getByRole("button", { name: "前往登录" }).click();

    await page.fill("#nk-login-id", "rec_owner");
    await page.fill("#nk-login-pwd", "RecurOwnerPass!2026");
    await page.getByRole("button", { name: "登录" }).click();
    await expect(page).toHaveURL(/\/projects$/);

    await page.getByTestId("open-create-project-modal").click();
    await page.getByTestId("new-project-name").fill("T042 Recur Project");
    await page.getByTestId("create-project-submit").click();
    await expect(page.getByTestId("projects-info")).toBeVisible();

    const listJson = await (await page.request.get("/api/v1/projects")).json();
    const puid = listJson.projects[0].project_uid as string;
    await page.goto(`/projects/${puid}/tasks`);
    await expect(page.getByTestId("recurrence-panel")).toBeVisible({ timeout: 10000 });

    // Create monthly month-end series starting 2026-01-31 -> next_due_date = 2026-02-28
    await page.getByTestId("recur-title-input").fill("Month-End Close");
    await page.getByTestId("recur-freq-select").selectOption("monthly");
    await page.getByTestId("recur-first-due").fill("2026-01-31");
    await page.getByTestId("recur-create-btn").click();
    await expect(page.getByTestId("recur-list")).toContainText("2026-02-28");
    await expect(page.getByTestId("tasks-list")).toContainText("Month-End Close");

    const rJson = await (await page.request.get(`/api/v1/projects/${puid}/recurrences`)).json();
    const suid = rJson.series[0].series_uid as string;

    // Skip once -> jumps 2026-02-28 -> 2026-03-31
    await page.getByTestId(`recur-skip-${suid}`).click();
    await expect(page.getByTestId(`recur-next-${suid}`)).toContainText("2026-03-31");

    // Edit following -> series title becomes "Month-End Close v2", historical task stays "Month-End Close"
    await page.getByTestId(`recur-edit-input-${suid}`).fill("Month-End Close v2");
    await page.getByTestId(`recur-edit-btn-${suid}`).click();
    await expect(page.getByTestId(`recur-row-${suid}`)).toContainText("Month-End Close v2");
    await expect(page.getByTestId("tasks-list")).toContainText("Month-End Close");
    await expect(page.getByTestId("tasks-list")).not.toContainText("Month-End Close v2");

    // End series -> shows Ended badge
    await page.getByTestId(`recur-end-${suid}`).click();
    await expect(page.getByTestId(`recur-ended-${suid}`)).toBeVisible();

    // zh-CN & en axe-core 0 violations
    await runAxe(page);
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await runAxe(page);

    await ctx.close();
  });
});

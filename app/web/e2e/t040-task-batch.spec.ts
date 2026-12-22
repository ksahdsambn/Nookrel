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

test.describe("T040 list view batch operations & conflict-aware undo", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("batch moves 3 tasks, manually edits 1, undoes batch restoring only 2 non-conflicting & preserving exact list counts", async ({
    browser,
  }) => {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();

    await page.goto("/");
    await page.fill("#nk-setup-token", initToken);
    await page.fill("#nk-setup-team", "Batch Team");
    await page.fill("#nk-setup-user", "batch_owner");
    await page.fill("#nk-setup-pwd", "BatchOwnerPass!2026");
    await page.getByRole("button", { name: "完成初始化" }).click();
    await page.getByRole("button", { name: "前往登录" }).click();

    await page.fill("#nk-login-id", "batch_owner");
    await page.fill("#nk-login-pwd", "BatchOwnerPass!2026");
    await page.getByRole("button", { name: "登录" }).click();
    await expect(page).toHaveURL(/\/projects$/);

    await page.getByTestId("open-create-project-modal").click();
    await page.getByTestId("new-project-name").fill("T040 Batch Project");
    await page.getByTestId("create-project-submit").click();
    await expect(page.getByTestId("projects-info")).toBeVisible();

    const listJson = await (await page.request.get("/api/v1/projects")).json();
    const puid = listJson.projects[0].project_uid;
    await page.goto(`/projects/${puid}/tasks`);
    await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 10000 });

    // Create List A and List B
    await page.getByTestId("new-list-name").fill("List A");
    await page.getByTestId("create-list-btn").click();
    await expect(page.getByRole("button", { name: "List A (0)" })).toBeVisible();

    await page.getByTestId("new-list-name").fill("List B");
    await page.getByTestId("create-list-btn").click();
    await expect(page.getByRole("button", { name: "List B (0)" })).toBeVisible();

    // Create 3 tasks in List A
    for (const title of ["Item 1", "Item 2", "Item 3"]) {
      await page.getByTestId("new-task-title").fill(title);
      await page.getByTestId("new-task-list").selectOption({ label: "List A" });
      await page.getByTestId("create-task-btn").click();
      await expect(page.getByTestId("tasks-list")).toContainText(title);
    }
    await expect(page.getByRole("button", { name: "List A (3)" })).toBeVisible();
    await expect(page.getByRole("button", { name: "List B (0)" })).toBeVisible();

    // Select all 3 & batch move to List B
    await page.getByTestId("batch-select-all").click();
    await expect(page.getByTestId("batch-toolbar")).toBeVisible();
    await page.getByTestId("batch-move-select").selectOption({ label: "List B" });
    await page.getByTestId("batch-move-btn").click();
    await expect(page.getByTestId("batch-undo-banner")).toBeVisible();
    await expect(page.getByRole("button", { name: "List A (0)" })).toBeVisible();
    await expect(page.getByRole("button", { name: "List B (3)" })).toBeVisible();

    // Manually edit Item 2 -> creates version conflict for Item 2
    await page.getByRole("button", { name: "Item 2" }).click();
    await page.getByTestId("edit-task-title").fill("Item 2 Edited");
    await page.getByTestId("save-task-btn").click();
    await expect(page.getByTestId("tasks-info")).toBeVisible();

    // Click Undo Batch -> restores 2 non-conflicting (Item 1, Item 3) to List A; skips Item 2 in List B!
    await page.getByTestId("batch-undo-btn").click();
    await expect(page.getByTestId("batch-undo-result")).toContainText("2");
    await expect(page.getByTestId("batch-undo-result")).toContainText("1");
    await expect(page.getByRole("button", { name: "List A (2)" })).toBeVisible();
    await expect(page.getByRole("button", { name: "List B (1)" })).toBeVisible();

    // zh-CN & en axe-core 0 violations
    await runAxe(page);
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await runAxe(page);

    await ctx.close();
  });
});

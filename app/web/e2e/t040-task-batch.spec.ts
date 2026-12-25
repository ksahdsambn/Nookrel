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

test.describe("T040 list view batch operations & conflict-aware undo", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("batch moves 3 tasks, manually edits 1, undoes batch restoring only 2 non-conflicting & preserving exact list counts", async ({
    browser,
  }) => {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();

    await ensureUserAndLoginUi(page, {
      initToken,
      teamName: "Batch Team",
      username: "batch_owner",
      password: "BatchOwnerPass!2026",
      locale: "zh-CN",
    });

    const suf = Date.now().toString(36).slice(-4);
    await page.getByTestId("open-create-project-modal").click();
    await page.getByTestId("new-project-name").fill(`T040 Batch ${suf}`);
    await page.getByTestId("create-project-submit").click();
    await expect(page.getByTestId("projects-info")).toBeVisible();

    const listJson = await (await page.request.get("/api/v1/projects")).json();
    const puid = listJson.projects.find((p: { name: string }) => p.name === `T040 Batch ${suf}`)
      .project_uid as string;
    await page.goto(`/projects/${puid}/tasks`);
    await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 10000 });

    // Create List A and List B via + New List Popover
    await page.getByTestId("open-create-list-btn").click();
    await page.getByTestId("new-list-name").fill("List A");
    await page.getByTestId("create-list-btn").click();
    await expect(page.locator(".tw-group-title", { hasText: "List A" })).toBeVisible();

    await page.getByTestId("open-create-list-btn").click();
    await page.getByTestId("new-list-name").fill("List B");
    await page.getByTestId("create-list-btn").click();
    await expect(page.locator(".tw-group-title", { hasText: "List B" })).toBeVisible();

    const wsLists = (await (await page.request.get(`/api/v1/projects/${puid}/tasks/workspace`)).json())
      .lists as Array<{ list_uid: string; name: string }>;
    const listAUid = wsLists.find((l) => l.name === "List A")!.list_uid;
    const listBUid = wsLists.find((l) => l.name === "List B")!.list_uid;

    // Create 3 tasks in List A via TaskQuickAdd
    await page.getByTestId(`quick-add-${listAUid}-trigger`).click();
    for (const title of ["Item 1", "Item 2", "Item 3"]) {
      await page.getByTestId(`quick-add-${listAUid}-title`).fill(title);
      await page.getByTestId(`quick-add-${listAUid}-submit`).click();
      await expect(page.getByTestId(`task-group-${listAUid}`)).toContainText(title);
    }
    await expect(page.getByTestId(`task-group-${listAUid}`).locator(".tw-group-head .nk-badge")).toHaveText("3");
    await expect(page.getByTestId(`task-group-${listBUid}`).locator(".tw-group-head .nk-badge")).toHaveText("0");

    // Enable batch mode -> Select all 3 & batch move to List B
    await page.getByTestId("tasks-more-menu-btn").click();
    await page.getByTestId("toggle-batch-mode-btn").click();
    await expect(page.getByTestId("batch-toolbar")).toBeVisible();
    await page.getByTestId("batch-select-all").click();
    await page.getByTestId("batch-move-select").selectOption({ label: "List B" });
    await page.getByTestId("batch-move-btn").click();
    await expect(page.getByTestId("batch-undo-banner")).toBeVisible();
    await expect(page.getByTestId(`task-group-${listAUid}`).locator(".tw-group-head .nk-badge")).toHaveText("0");
    await expect(page.getByTestId(`task-group-${listBUid}`).locator(".tw-group-head .nk-badge")).toHaveText("3");

    // Manually edit Item 2 -> creates version conflict for Item 2
    await page.locator('[data-testid^="task-row-"]', { hasText: "Item 2" }).click();
    await page.getByTestId("edit-task-title").fill("Item 2 Edited");
    await page.getByTestId("save-task-btn").click();
    await expect(page.getByTestId("tasks-info")).toBeVisible();
    await page.keyboard.press("Escape");

    // Click Undo Batch -> restores 2 non-conflicting (Item 1, Item 3) to List A; skips Item 2 in List B!
    await page.getByTestId("batch-undo-btn").click();
    await expect(page.getByTestId("batch-undo-result")).toContainText("2");
    await expect(page.getByTestId("batch-undo-result")).toContainText("1");
    await expect(page.getByTestId(`task-group-${listAUid}`).locator(".tw-group-head .nk-badge")).toHaveText("2");
    await expect(page.getByTestId(`task-group-${listBUid}`).locator(".tw-group-head .nk-badge")).toHaveText("1");

    await runAxe(page);
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await runAxe(page);

    await ctx.close();
  });
});

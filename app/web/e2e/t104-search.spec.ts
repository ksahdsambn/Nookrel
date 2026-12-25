import { expect, test } from "./support/v030";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const BASE = process.env.NOOKREL_E2E_BASE_URL ?? "http://127.0.0.1:18080";
const INIT_TOKEN = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

async function runAxe(page: import("@playwright/test").Page) {
  await page.addScriptTag({ content: axeSource });
  const results = await page.evaluate(async () => {
    // @ts-expect-error axe injected globally
    return await window.axe.run();
  });
  expect(results.violations, JSON.stringify(results.violations)).toEqual([]);
}

test.describe("T104 Global Ctrl+K Search, Project Search, Filters & Return Retention", () => {
  test("opens via Ctrl+K, filters by type/project, opens hit, retains filters on return, bilingual + axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const page = await ctx.newPage();

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T104 Team",
          admin_username: "admin104",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin104", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(loginRes.status()).toBe(200);
    const loginJson = await loginRes.json();
    const csrf = loginJson.csrf_token as string;

    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: "搜索验证项目Alpha104" },
      headers: { origin, "x-csrf-token": csrf },
    });
    expect(projRes.status()).toBe(201);
    const puid = (await projRes.json()).project.project_uid as string;

    const tRes = await page.request.post(`${BASE}/api/v1/projects/${puid}/tasks`, {
      data: {
        title: "研发搜索验证任务E2E104",
        description: "包含关键短语 季度验收指标104",
      },
      headers: { origin, "x-csrf-token": csrf },
    });
    expect(tRes.status()).toBe(201);

    const dRes = await page.request.post(`${BASE}/api/v1/projects/${puid}/docs`, {
      data: {
        title: "研发搜索验证文档E2E104",
        blocks: [
          {
            block_uid: "b104",
            block_type: "paragraph",
            plain_text: "包含关键短语 季度验收指标104 正文",
          },
        ],
      },
      headers: { origin, "x-csrf-token": csrf },
    });
    expect(dRes.status()).toBe(201);

    // 1. Open app & trigger Global Search via Ctrl+K
    await page.goto(`${BASE}/projects`);
    await expect(page.getByTestId("tool-search")).toBeVisible({ timeout: 15000 });
    await page.keyboard.press("Control+k");
    await expect(page.getByTestId("panel-search")).toBeVisible();
    await page.getByTestId("search-query-input").fill("季度验收指标104");
    await page.getByTestId("search-filter-type").selectOption("task");
    await page.getByTestId("search-submit-btn").click();

    await expect(page.getByTestId("search-result-count")).toContainText("1");
    await expect(page.getByTestId("search-hit-task")).toBeVisible();
    await runAxe(page);

    // 2. Click result -> navigates to task view, shows "Return to search results"
    await page.getByTestId("search-hit-task").click();
    await expect(page.getByTestId("return-to-search")).toBeVisible();

    // 3. Return to search -> retains original query and typeFilter = "task"!
    await page.getByTestId("return-to-search").click();
    await expect(page.getByTestId("panel-search")).toBeVisible();
    await expect(page.getByTestId("search-query-input")).toHaveValue("季度验收指标104");
    await expect(page.getByTestId("search-filter-type")).toHaveValue("task");
    await page.getByTestId("search-close-btn").click();

    // 4. Navigate into project and test project-scoped search button
    await page.goto(`${BASE}/projects/${puid}`);
    await expect(page.getByTestId("project-search-btn")).toBeVisible({ timeout: 10000 });
    await page.getByTestId("project-search-btn").click();
    await expect(page.getByTestId("panel-search")).toBeVisible();
    await expect(page.getByTestId("search-filter-project")).toHaveValue(puid);

    // 5. Switch locale to English and verify bilingual UI + axe 0 violations
    await page.getByTestId("search-close-btn").click();
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();

    await expect(page.getByTestId("project-search-btn")).toHaveAttribute(
      "aria-label",
      "Project search",
    );
    await page.getByTestId("project-search-btn").click();
    await expect(page.getByTestId("search-submit-btn")).toContainText("Search");
    await runAxe(page);

    await ctx.close();
  });
});

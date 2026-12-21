import { test, expect } from "@playwright/test";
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

test.describe("T056 Doc folders, duplicate/template/pin/favorite, bidirectional links & paragraph comments", () => {
  test("creates folder, pins/favorites/duplicates doc, links doc<->task with backlinks & resolves/reopens paragraph comment", async ({
    browser,
  }) => {
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const page = await ctx.newPage();
    const origin = new URL(BASE).origin;

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "T056 Team",
          admin_username: "admin56",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin56", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await lr.json()).csrf_token as string;
    const suf = Date.now().toString().slice(-5);
    const pr = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `Org56-${suf}`, description: "T056", timezone: "Asia/Shanghai" },
      headers: { origin, "x-csrf-token": csrf },
    });
    const puid = (await pr.json()).project.project_uid as string;

    const d1r = await page.request.post(`${BASE}/api/v1/projects/${puid}/docs`, {
      data: { title: "主文档A", blocks: [{ block_type: "paragraph", attrs: {}, content: [{ type: "text", text: "主文档正文" }] }] },
      headers: { origin, "x-csrf-token": csrf },
    });
    const d1Uid = (await d1r.json()).document.doc_uid as string;

    const d2r = await page.request.post(`${BASE}/api/v1/projects/${puid}/docs`, {
      data: { title: "被引用文档B", blocks: [{ block_type: "paragraph", attrs: {}, content: [{ type: "text", text: "目标内容" }] }] },
      headers: { origin, "x-csrf-token": csrf },
    });
    const d2Uid = (await d2r.json()).document.doc_uid as string;

    await page.goto(`${BASE}/projects/${puid}/docs`);
    await page.getByTestId("doc-folder-input").fill("产品设计目录");
    await page.getByTestId("doc-folder-create-btn").click();
    await expect(page.getByTestId("doc-folders-list")).toContainText("产品设计目录");

    // Open doc1, pin, favorite, mark template, add reference to doc2, add comment, resolve & reopen!
    await page.getByTestId(`open-doc-${d1Uid}`).click();
    await page.getByTestId("doc-pin-btn").click();
    await page.getByTestId("doc-fav-btn").click();
    await page.getByTestId("doc-template-btn").click();

    await page.getByTestId("doc-link-target-input").fill(d2Uid);
    await page.getByTestId("doc-link-add-btn").click();
    await expect(page.getByTestId("doc-links-list")).toContainText("被引用文档B");

    await page.getByTestId("doc-comment-input").fill("段落审阅意见");
    await page.getByTestId("doc-comment-add-btn").click();
    await expect(page.getByTestId("doc-comments-list")).toContainText("段落审阅意见");

    const toggleBtn = page.getByTestId("doc-comments-list").locator("button").first();
    await toggleBtn.click();
    await expect(toggleBtn).toContainText("重新打开");
    await toggleBtn.click();
    await expect(toggleBtn).toContainText("解决");

    await runAxe(page);

    // Duplicate doc1 -> opens new copy with fresh title "(Copy)"
    await page.getByTestId("doc-copy-btn").click();
    await expect(page.getByTestId("doc-title-input")).toHaveValue(/Copy/);

    // Go back and open doc2 -> verify backlink from doc1 appears!
    await page.getByTestId("doc-back-btn").click();
    await page.getByTestId(`open-doc-${d2Uid}`).click();
    await expect(page.getByTestId("doc-backlinks-list")).toContainText("主文档A");

    await ctx.close();
  });
});

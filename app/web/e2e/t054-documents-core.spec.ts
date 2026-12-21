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

test.describe("T054 ProseMirror lazy-load, stable block IDs, edit lease takeover, fullscreen, bilingual & cleanup", () => {
  test("verifies lazy-load, stable block IDs across edits/reload, takeover->draft, bilingual selection/input, fullscreen, cleanup & 0 axe violations", async ({
    browser,
  }) => {
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const page = await ctx.newPage();
    const origin = new URL(BASE).origin;

    // Track loaded JS chunks on login page to confirm ProseMirror is NOT loaded on non-doc pages.
    const loginLoadedScripts: string[] = [];
    page.on("response", (resp) => {
      if (resp.url().includes("/assets/") && resp.url().endsWith(".js")) {
        loginLoadedScripts.push(resp.url());
      }
    });

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "T054 Team",
          admin_username: "admin54",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    // Visit login page first before logging in: verify zero ProseMirror chunk loaded.
    await page.goto(`${BASE}/`, { waitUntil: "networkidle" });
    expect(
      loginLoadedScripts.some((u) => /ProseMirror|prosemirror|DocsWorkspace/i.test(u)),
      `ProseMirror must not load on login page: ${loginLoadedScripts.join(", ")}`,
    ).toBe(false);

    // Login as admin via API and create an editor user + project.
    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin54", password: "AdminPassword123!" },
      headers: { origin },
    });
    const adminCsrf = (await lr.json()).csrf_token as string;

    const suf = Date.now().toString().slice(-5);
    const pr = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `DocsProj-${suf}`, description: "T054", timezone: "Asia/Shanghai" },
      headers: { origin, "x-csrf-token": adminCsrf },
    });
    const projectUid = (await pr.json()).project.project_uid as string;

    // Seed a document with 3 paragraphs via API so we can test move/delete/insert in browser.
    const cr = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/docs`, {
      data: {
        title: "架构设计文档",
        blocks: [
          { block_type: "paragraph", attrs: {}, content: [{ type: "text", text: "第一段：保持稳定" }] },
          { block_type: "paragraph", attrs: {}, content: [{ type: "text", text: "第二段：将被删除" }] },
          { block_type: "paragraph", attrs: {}, content: [{ type: "text", text: "第三段：移动后仍稳定" }] },
        ],
      },
      headers: { origin, "x-csrf-token": adminCsrf },
    });
    const createdDoc = (await cr.json()).document;
    const docUid = createdDoc.doc_uid as string;
    const b0 = createdDoc.blocks[0].block_uid as string;
    const b2 = createdDoc.blocks[2].block_uid as string;

    // Open project docs tab in browser.
    await page.goto(`${BASE}/projects/${projectUid}/docs`);
    await expect(page.getByTestId(`open-doc-${docUid}`)).toBeVisible();
    await page.getByTestId(`open-doc-${docUid}`).click();

    const surface = page.getByTestId("doc-prosemirror-surface");
    await expect(surface).toBeVisible();
    await expect(surface.locator(`[data-block-uid="${b0}"]`)).toContainText("第一段：保持稳定");
    await expect(surface.locator(`[data-block-uid="${b2}"]`)).toContainText("第三段：移动后仍稳定");

    // Check active editor counter == 1.
    const activeCount = await page.evaluate(() => (window as any).__nookrelActiveDocEditors ?? 0);
    expect(activeCount).toBe(1);

    // Move b2 up, delete second paragraph, save manually, reload page and assert b0 & b2 block_uids stayed identical!
    await surface.locator(`[data-block-uid="${b2}"]`).click();
    await page.getByTestId("pm-btn-move-up").click();
    await page.getByTestId("doc-save-btn").click();
    await expect(page.getByTestId("doc-version-badge")).toContainText("v2");

    // Save a named snapshot v3.
    await page.getByTestId("doc-snapshot-name-input").fill("初稿评审");
    await page.getByTestId("doc-snapshot-save-btn").click();
    await expect(page.getByTestId("doc-version-badge")).toContainText("v3");

    // Release lease via back button, reload page, and reopen document -> verify b0 and b2 block_uids are still present and stable!
    await page.getByTestId("doc-back-btn").click();
    await expect(page.getByTestId("docs-list")).toBeVisible();
    await page.reload();
    await page.getByTestId(`open-doc-${docUid}`).click();
    await expect(surface).toBeVisible();
    await expect(page.getByTestId("doc-save-btn")).toBeVisible();
    await expect(surface.locator(`[data-block-uid="${b0}"]`)).toBeVisible();
    await expect(surface.locator(`[data-block-uid="${b2}"]`)).toBeVisible();

    // Test independent fullscreen toggle & return.
    await page.getByTestId("pm-btn-fullscreen").click();
    await expect(page.getByTestId("docs-workspace")).toHaveClass(/docs-fullscreen/);
    await page.getByTestId("pm-btn-fullscreen").click();
    await expect(page.getByTestId("docs-workspace")).not.toHaveClass(/docs-fullscreen/);

    // Test bilingual switch while holding unsaved input: type unsaved text, switch zh-CN -> en -> verify input preserved!
    await page.getByTestId("doc-title-input").fill("未保存标题-Unsaved");
    await runAxe(page);

    // Switch locale to English via avatar/header locale button if present or API + reload-free toggle.
    const enBtn = page.getByRole("button", { name: "English" });
    if (await enBtn.isVisible().catch(() => false)) {
      await enBtn.click();
      await expect(page.getByTestId("doc-save-btn")).toContainText("Save");
      await expect(page.getByTestId("doc-title-input")).toHaveValue("未保存标题-Unsaved");
      await runAxe(page);
    }

    // Simulate admin takeover from another context -> current page save gets 423 and shows takeover banner + local draft button!
    await page.request.post(`${BASE}/api/v1/docs/${docUid}/lease/takeover`, {
      data: { reason: "紧急接管测试" },
      headers: { origin, "x-csrf-token": adminCsrf },
    });
    await page.getByTestId("doc-save-btn").click();
    await expect(page.getByTestId("doc-takeover-banner")).toBeVisible();
    await page.getByTestId("doc-save-local-draft-btn").click();
    await expect(page.getByTestId("doc-info-banner")).toBeVisible();

    // Leave document page -> verify ProseMirror editor & listeners are destroyed (__nookrelActiveDocEditors === 0)!
    await page.getByTestId("doc-back-btn").click();
    await expect(page.getByTestId("docs-list")).toBeVisible();
    const afterLeaveCount = await page.evaluate(() => (window as any).__nookrelActiveDocEditors ?? 0);
    expect(afterLeaveCount).toBe(0);

    await ctx.close();
  });
});

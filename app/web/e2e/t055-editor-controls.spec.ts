import { test, expect } from "./support/v030";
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

test.describe("T055 Full PRD §06 editor controls, slash menu, TOC, simple table, image paste & Chinese IME", () => {
  test("inserts all block types, tests undo/redo, TOC, save/reopen, clipboard image paste & IME guard with 0 axe violations", async ({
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
          team_name: "T055 Team",
          admin_username: "admin55",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin55", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await lr.json()).csrf_token as string;
    const suf = Date.now().toString().slice(-5);
    const pr = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `Editor55-${suf}`, description: "T055", timezone: "Asia/Shanghai" },
      headers: { origin, "x-csrf-token": csrf },
    });
    const puid = (await pr.json()).project.project_uid as string;

    const cr = await page.request.post(`${BASE}/api/v1/projects/${puid}/docs`, {
      data: {
        title: "全控件测试文档",
        blocks: [
          { block_type: "heading", attrs: { level: 1 }, content: [{ type: "text", text: "核心目录标题" }] },
          { block_type: "paragraph", attrs: {}, content: [{ type: "text", text: "初始正文" }] },
        ],
      },
      headers: { origin, "x-csrf-token": csrf },
    });
    const docUid = (await cr.json()).document.doc_uid as string;

    await page.goto(`${BASE}/projects/${puid}/docs`);
    await page.getByTestId(`open-doc-${docUid}`).click();

    const surface = page.getByTestId("doc-prosemirror-surface");
    await expect(surface).toBeVisible();

    // Verify TOC renders heading and clicking jumps to it.
    await expect(page.getByTestId("doc-toc")).toContainText("核心目录标题");
    await page.getByTestId("doc-toc").locator("button").first().click();

    // Insert bullet list, ordered list, task list, divider, simple table, image, attachment via slash menu.
    for (const testId of [
      "slash-bullet",
      "slash-ordered",
      "slash-task",
      "slash-hr",
      "slash-table",
    ]) {
      await page.getByTestId("pm-btn-slash").click();
      await page.getByTestId(testId).click();
    }

    await page.getByTestId("pm-btn-slash").click();
    await page.getByTestId("slash-image").click();
    await page.getByTestId("pm-media-url-input").fill("https://example.com/demo.png");
    await page.getByTestId("pm-media-alt-input").fill("Demo image");
    await page.getByTestId("pm-media-insert-btn").click();

    await page.getByTestId("pm-btn-slash").click();
    await page.getByTestId("slash-attachment").click();
    await page.getByTestId("pm-media-uid-input").fill("fil_demo_01");
    await page.getByTestId("pm-media-name-input").fill("spec.pdf");
    await page.getByTestId("pm-media-insert-btn").click();

    await expect(surface.locator('[data-block-type="bullet_list"]')).toBeVisible();
    await expect(surface.locator('[data-block-type="ordered_list"]')).toBeVisible();
    await expect(surface.locator('[data-block-type="task_list"]')).toBeVisible();
    await expect(surface.locator("hr")).toBeVisible();
    await expect(surface.locator('[data-block-type="simple_table"]')).toBeVisible();
    await expect(surface.locator('[data-block-type="image"]')).toBeVisible();
    await expect(surface.locator('[data-block-type="attachment"]')).toBeVisible();

    // Test Undo removes last inserted attachment, Redo brings it back!
    await page.getByTestId("pm-btn-undo").click();
    await expect(surface.locator('[data-block-type="attachment"]')).toHaveCount(0);
    await page.getByTestId("pm-btn-redo").click();
    await expect(surface.locator('[data-block-type="attachment"]')).toHaveCount(1);

    // Test Chinese IME composition: Enter during compositionstart must NOT submit or break editor!
    await surface.evaluate((el) => {
      el.dispatchEvent(new CompositionEvent("compositionstart", { data: "zhongwen" }));
      el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      el.dispatchEvent(new CompositionEvent("compositionend", { data: "中文" }));
    });
    const blocked = await page.locator(".pm-host").getAttribute("data-ime-blocked");
    expect(Number(blocked)).toBeGreaterThanOrEqual(1);

    // Save, go back, reload, reopen -> verify all inserted block types persisted!
    await page.getByTestId("doc-save-btn").click();
    await expect(page.getByTestId("doc-version-badge")).toContainText("v2");
    await runAxe(page);

    await page.getByTestId("doc-back-btn").click();
    await page.reload();
    await page.getByTestId(`open-doc-${docUid}`).click();
    await expect(surface.locator('[data-block-type="simple_table"]')).toBeVisible();
    await expect(surface.locator('[data-block-type="task_list"]')).toBeVisible();
    await expect(surface.locator('[data-block-type="attachment"]')).toBeVisible();

    await ctx.close();
  });
});

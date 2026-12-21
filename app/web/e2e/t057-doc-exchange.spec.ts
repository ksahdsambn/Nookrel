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

test.describe("T057 Markdown & DOCX import preview, sanitization diff list & export", () => {
  test("previews Markdown with sanitization warning, commits preserving original, exports MD & DOCX with 0 axe violations", async ({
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
          team_name: "T057 Team",
          admin_username: "admin57",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin57", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await lr.json()).csrf_token as string;
    const suf = Date.now().toString().slice(-5);
    const pr = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `Exch57-${suf}`, description: "T057", timezone: "Asia/Shanghai" },
      headers: { origin, "x-csrf-token": csrf },
    });
    const puid = (await pr.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${puid}/docs`);
    await page
      .getByTestId("doc-import-md-input")
      .fill("# 中文导入测试\n\n- 要点甲\n\n| 项 | 值 |\n| --- | --- |\n| 费 | $30 |\n\n正文<script>alert(1)</script>完成");
    await page.getByTestId("doc-import-preview-btn").click();
    await expect(page.getByTestId("doc-import-preview-panel")).toContainText("sanitized");
    await runAxe(page);

    await page.getByTestId("doc-import-commit-btn").click();
    await expect(page.getByTestId("doc-prosemirror-surface")).toContainText("中文导入测试");

    await page.getByTestId("doc-export-md-btn").click();
    await expect(page.getByTestId("doc-exported-md")).toContainText("# 中文导入测试");
    await expect(page.getByTestId("doc-exported-md")).not.toContainText("<script>");

    const docxHref = await page.getByTestId("doc-export-docx-link").getAttribute("href");
    expect(docxHref).toBeTruthy();
    const docxResp = await page.request.get(`${BASE}${docxHref}`);
    expect(docxResp.status()).toBe(200);
    expect(docxResp.headers()["content-type"]).toContain("wordprocessingml.document");
    const body = await docxResp.body();
    expect(body[0]).toBe(0x50); // 'P'
    expect(body[1]).toBe(0x4b); // 'K' (ZIP magic)

    await runAxe(page);
    await ctx.close();
  });
});

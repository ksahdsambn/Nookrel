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

test.describe("T058 Shared paginated preview & pure-Rust multi-page Chinese PDF export", () => {
  test("renders shared multi-page preview and downloads matching %PDF-1.4 with embedded font stream & 0 axe violations", async ({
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
          team_name: "T058 Team",
          admin_username: "admin58",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin58", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lr.status()).toBe(200);
    const csrf = (await lr.json()).csrf_token as string;
    const suf = Date.now().toString().slice(-5);
    const pr = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `Pdf58-${suf}`, description: "T058", timezone: "Asia/Shanghai" },
      headers: { origin, "x-csrf-token": csrf },
    });
    const puid = (await pr.json()).project.project_uid as string;

    const blocks = [];
    for (let i = 1; i <= 50; i++) {
      blocks.push({
        block_type: "paragraph",
        attrs: {},
        content: [{ type: "text", text: `第 ${i} 段：多页中文分页预览与离线 PDF 导出一致性验证。` }],
      });
    }
    const dr = await page.request.post(`${BASE}/api/v1/projects/${puid}/docs`, {
      data: { title: "多页中文排版文档", blocks },
      headers: { origin, "x-csrf-token": csrf },
    });
    const docUid = (await dr.json()).document.doc_uid as string;

    await page.goto(`${BASE}/projects/${puid}/docs`);
    await page.getByTestId(`open-doc-${docUid}`).click();
    await page.getByTestId("doc-more-menu-btn").click();
    await page.getByTestId("doc-preview-pages-btn").click();

    await expect(page.getByTestId("doc-paginated-preview")).toBeVisible();
    await expect(page.getByTestId("doc-preview-page-1")).toBeVisible();
    await expect(page.getByTestId("doc-preview-page-2")).toBeVisible();
    await runAxe(page);
    await page.keyboard.press("Escape");

    await page.getByTestId("doc-more-menu-btn").click();
    const pdfHref = await page.getByTestId("doc-export-pdf-link").getAttribute("href");
    expect(pdfHref).toBeTruthy();
    const pdfResp = await page.request.get(`${BASE}${pdfHref}`);
    expect(pdfResp.status()).toBe(200);
    expect(pdfResp.headers()["content-type"]).toBe("application/pdf");
    expect(Number(pdfResp.headers()["x-nookrel-pdf-pages"])).toBeGreaterThanOrEqual(2);
    const pdfBuf = await pdfResp.body();
    expect(pdfBuf.subarray(0, 8).toString("ascii")).toBe("%PDF-1.4");
    const pdfLatin1 = pdfBuf.toString("latin1");
    expect(
      pdfLatin1.includes("/FontFile2") || pdfLatin1.includes("/FontFile3"),
      "Exported PDF must embed a subset /FontFile2 or /FontFile3 glyph stream",
    ).toBe(true);

    await ctx.close();
  });
});

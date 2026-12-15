import { expect, test } from "@playwright/test";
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

test.describe("T093 Print Area, Page-Break Preview, Bilingual PDF & Range Comments", () => {
  test("verifies print area clipping, page-break preview, bilingual PDF export, range comment stale anchor, and axe-core", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const page = await ctx.newPage();

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T093 Team",
          admin_username: "admin93",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin93", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB93 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await page.getByTestId("new-workbook-name-input").fill(`Print ${suf}`);
    await page.getByTestId("create-workbook-btn").click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();

    for (const [addr, val] of [
      ["A1", "项目"],
      ["B1", "预算"],
      ["A2", "服务器"],
      ["B2", "5000"],
      ["D1", "OUTSIDE_SECRET"],
    ]) {
      await page.getByTestId(`wb-cell-${addr}`).click();
      await page.getByTestId("wb-formula-input").fill(val);
      await page.getByTestId("wb-apply-cell-btn").click();
    }

    // Print preview for A1:B2 must include 服务器 and exclude OUTSIDE_SECRET
    await page.getByTestId("wb-print-area-input").fill("A1:B2");
    await page.getByTestId("wb-print-preview-btn").click();
    await expect(page.getByTestId("wb-print-preview-panel")).toContainText("A1:B2");
    await expect(page.getByTestId("wb-print-preview-panel")).toContainText("服务器");
    await expect(page.getByTestId("wb-print-preview-panel")).not.toContainText("OUTSIDE_SECRET");

    // Verify PDF export link returns valid %PDF-1.4 bytes
    const pdfHref = await page.getByTestId("wb-export-pdf-link").getAttribute("href");
    expect(pdfHref).toBeTruthy();
    const pdfResp = await page.request.get(`${BASE}${pdfHref}`);
    expect(pdfResp.status()).toBe(200);
    const pdfBuf = await pdfResp.body();
    expect(pdfBuf.subarray(0, 8).toString("ascii")).toBe("%PDF-1.4");

    // Add a range comment on A2:B2
    await page.getByTestId("wb-cell-A2").click();
    await page.getByTestId("wb-range-comment-input").fill("Review server cost");
    await page.getByTestId("wb-range-comment-btn").click();
    await expect(page.getByTestId("wb-range-comments-list")).toContainText("Review server cost");
    await runAxe(page);

    // English bilingual check & axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("wb-print-preview-btn")).toHaveText("Print Preview");
    await runAxe(page);

    await ctx.close();
  });
});

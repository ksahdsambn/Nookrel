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

test.describe("T097 Closed-Tab Persistent Background Workbook Jobs", () => {
  test("enqueues background XLSX & PDF jobs, closes browser tab immediately, reopens and downloads verified artifacts, and passes bilingual axe-core", async ({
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
          team_name: "Nookrel T097 Team",
          admin_username: "admin97",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin97", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB97 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await page.getByTestId("new-workbook-name-input").fill(`BG97 ${suf}`);
    await page.getByTestId("create-workbook-btn").click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();

    // Enter a value and a formula
    await page.getByTestId("wb-cell-A1").click();
    await page.getByTestId("wb-formula-input").fill("250");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-cell-A1")).toHaveText("250");

    await page.getByTestId("wb-cell-B1").click();
    await page.getByTestId("wb-formula-input").fill("=A1*4");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-cell-B1")).toHaveText("1000");

    // Enqueue background XLSX export via UI, capture jobId, then CLOSE THE TAB!
    await page.getByTestId("wb-bg-xlsx-btn").click();
    await expect(page.getByTestId("wb-bg-job-status")).toBeVisible();
    const jobId = await page.getByTestId("wb-bg-job-status").getAttribute("data-job-id");
    expect(jobId).toBeTruthy();

    // Also enqueue a delayed background PDF export directly so it executes AFTER tab close!
    const wbsRes = await page.request.get(`${BASE}/api/v1/projects/${projectUid}/workbooks`);
    const wbUid = (await wbsRes.json()).workbooks[0].workbook_uid as string;
    const pdfEnq = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/workbooks/${wbUid}/jobs`, {
      data: { job_kind: "export_pdf", delay_ms: 250, locale: "zh-CN" },
      headers: { origin, "x-csrf-token": csrf },
    });
    expect(pdfEnq.status()).toBe(202);
    const pdfJobId = (await pdfEnq.json()).job.job_id as string;

    // Close browser tab completely while background PDF job is still pending!
    await page.close();

    // Open a brand-new tab and verify both background jobs completed offline and artifacts download cleanly!
    const page2 = await ctx.newPage();
    let pdfStatus = "";
    for (let i = 0; i < 40; i++) {
      const r = await page2.request.get(`${BASE}/api/v1/projects/${projectUid}/workbooks/${wbUid}/jobs/${pdfJobId}`);
      const j = (await r.json()).job;
      pdfStatus = j.status;
      if (pdfStatus === "succeeded") break;
      await new Promise((res) => setTimeout(res, 100));
    }
    expect(pdfStatus).toBe("succeeded");

    const xlsxArt = await page2.request.get(
      `${BASE}/api/v1/projects/${projectUid}/workbooks/${wbUid}/jobs/${jobId}/artifact`,
    );
    expect(xlsxArt.status()).toBe(200);
    expect((await xlsxArt.body()).subarray(0, 2).toString("utf8")).toBe("PK");

    const pdfArt = await page2.request.get(
      `${BASE}/api/v1/projects/${projectUid}/workbooks/${wbUid}/jobs/${pdfJobId}/artifact`,
    );
    expect(pdfArt.status()).toBe(200);
    expect((await pdfArt.body()).subarray(0, 5).toString("utf8")).toBe("%PDF-");

    // Verify bilingual UI & axe-core on reopened tab
    await page2.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await runAxe(page2);
    await page2.getByTestId("tool-avatar").click();
    await page2.getByRole("button", { name: "English" }).click();
    await page2.getByTestId("tool-avatar").click();
    await runAxe(page2);

    await ctx.close();
  });
});

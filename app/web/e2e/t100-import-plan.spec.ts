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

test.describe("T100 Deterministic Import Change Plans", () => {
  test("generates deterministic change plan with duplicate handling and zero business table writes in bilingual UI", async ({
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
          team_name: "Nookrel T100 Team",
          admin_username: "admin100",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin100", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `PLN100 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    const csvText = [
      "Code,Owner,Fee",
      "00101,Alice,$30.00",
      "00101,Bob,$40.00",
      "00102,Carol,$50.00",
    ].join("\n");

    await page.goto(`${BASE}/projects/${projectUid}/files`, { waitUntil: "networkidle" });
    await page.getByTestId("file-upload-input").setInputFiles({
      name: `plan_${suf}.csv`,
      mimeType: "text/csv",
      buffer: Buffer.from(csvText, "utf8"),
    });
    await expect(page.getByText(`plan_${suf}.csv`)).toBeVisible({ timeout: 15_000 });
    await page.getByRole("button", { name: `plan_${suf}.csv` }).click();

    await page.getByTestId("exchange-create-import-session-btn").click();
    await page.getByTestId("exchange-inspect-import-btn").click();
    await expect(page.getByTestId("exchange-save-mapping-btn")).toBeVisible();
    await page.getByTestId("exchange-save-mapping-btn").click();
    await expect(page.getByTestId("exchange-generate-plan-btn")).toBeVisible();

    await page.getByTestId("exchange-generate-plan-btn").click();
    await expect(page.getByTestId("exchange-plan-preview")).toBeVisible();
    await expect(page.getByTestId("exchange-plan-counts")).toContainText("读取 3");
    await expect(page.getByTestId("exchange-plan-counts")).toContainText("新建 2");
    await expect(page.getByTestId("exchange-plan-counts")).toContainText("跳过 1");
    const hash1 = (await page.getByTestId("exchange-plan-hash").textContent())?.trim();
    expect(hash1).toBeTruthy();

    // Regenerate identical plan -> identical plan_hash
    await page.getByTestId("exchange-generate-plan-btn").click();
    const hash2 = (await page.getByTestId("exchange-plan-hash").textContent())?.trim();
    expect(hash2).toBe(hash1);

    // Verify ZERO business tables written
    const tbls = await (await page.request.get(`${BASE}/api/v1/projects/${projectUid}/tables`)).json();
    expect(tbls.tables.length).toBe(0);

    await runAxe(page);
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("exchange-generate-plan-btn")).toContainText("Generate Change Plan");
    await runAxe(page);

    await ctx.close();
  });
});

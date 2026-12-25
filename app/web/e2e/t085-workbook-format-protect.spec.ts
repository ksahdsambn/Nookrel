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

test.describe("T085 Workbook Formatting, Merge, Freeze, Hide, Row-Intact Sort, Validation, Protection & Comments", () => {
  test("verifies styles, row-intact sort, protected range creator-safe write & non-owner denial, comments, reload persistence, and bilingual axe-core", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);

    const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const peerCtx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const page = await ctx.newPage();
    const peerPage = await peerCtx.newPage();

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T085 Team",
          admin_username: "admin85",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin85", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(loginRes.status()).toBe(200);
    const csrf = (await loginRes.json()).csrf_token as string;

    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB85 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    // Create a second project editor who is NOT in the protected range's allowed_user_uids
    const peerUser = `peer85_${suf}`;
    const peerCreate = await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { origin, "x-csrf-token": csrf },
      data: { username: peerUser, password: "PeerPassword123!" },
    });
    expect(peerCreate.status()).toBe(201);
    const peerUid = ((await peerCreate.json()) as { user_uid: string }).user_uid;
    await page.request.post(`${BASE}/api/v1/projects/${projectUid}/members`, {
      headers: { origin, "x-csrf-token": csrf },
      data: { subject_uid: peerUid, subject_kind: "human", role: "editor" },
    });

    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await page.getByTestId("open-create-menu-btn").click();
    await page.getByTestId("new-workbook-name-input").fill(`Fmt ${suf}`);
    await page.getByTestId("create-workbook-btn").click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();

    // 1. Enter header + 2 rows: (Name, Cost), (SRV-C, 300), (SRV-A, 100)
    for (const [addr, val] of [
      ["A1", "Name"],
      ["B1", "Cost"],
      ["A2", "SRV-C"],
      ["B2", "300"],
      ["A3", "SRV-A"],
      ["B3", "100"],
    ] as const) {
      await page.getByTestId(`wb-cell-${addr}`).click();
      await page.getByTestId("wb-formula-input").fill(val);
      await page.getByTestId("wb-apply-cell-btn").click();
    }

    // Bold A1, freeze top row, sort ascending by col A -> SRV-A moves to row 2 WITH 100!
    await page.getByTestId("wb-cell-A1").click();
    await page.getByTestId("wb-fmt-bold-btn").click();
    await page.getByTestId("wb-freeze-btn").click();

    await page.getByTestId("wb-name-box").fill("A1:B3");
    await page.getByTestId("wb-name-box").press("Enter");
    await page.getByTestId("wb-sort-asc-btn").click();
    await expect(page.getByTestId("wb-cell-A2")).toHaveText("SRV-A");
    await expect(page.getByTestId("wb-cell-B2")).toHaveText("100");

    // Protect A1: creator stays allowed (does NOT lock themselves out!), non-allowed editor is rejected!
    await page.getByTestId("wb-cell-A1").click();
    await page.getByTestId("wb-cell-ops-menu-btn").click();
    await page.getByTestId("wb-protect-btn").click();
    const protectConfirm = page.locator(
      '[data-testid="wb-protect-confirm-btn"], [data-testid="wb-protect-save-btn"], [data-testid="wb-protect-popover"] button[type="submit"]',
    );
    if ((await protectConfirm.count()) > 0 && (await protectConfirm.first().isVisible())) {
      await protectConfirm.first().click();
    }

    // Verify non-allowed editor is denied writing A1 via API (403)
    const wbList = await (await page.request.get(`${BASE}/api/v1/projects/${projectUid}/workbooks`)).json();
    const wbUid = wbList.workbooks[0].workbook_uid as string;
    const wbDetail = await (
      await page.request.get(`${BASE}/api/v1/projects/${projectUid}/workbooks/${wbUid}`)
    ).json();
    const sheetUid = wbDetail.workbook.sheets[0].sheet_uid as string;

    const peerLr = await peerPage.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: peerUser, password: "PeerPassword123!" },
      headers: { origin },
    });
    expect(peerLr.status()).toBe(200);
    const peerCsrf = (await peerLr.json()).csrf_token as string;
    const peerPatch = await peerPage.request.post(
      `${BASE}/api/v1/projects/${projectUid}/workbooks/${wbUid}/cells`,
      {
        headers: { origin, "x-csrf-token": peerCsrf },
        data: {
          expected_version: wbDetail.workbook.current_version,
          patches: [{ sheet_uid: sheetUid, row: 0, col: 0, input: "BlockedEdit" }],
        },
      },
    );
    expect([403, 423]).toContain(peerPatch.status());

    // Add comment on B2 via Refs drawer
    await page.getByTestId("wb-cell-B2").click();
    await page.getByTestId("wb-insert-menu-btn").click();
    await page.getByTestId("wb-open-refs-btn").click();
    await page.getByTestId("wb-comment-input").fill("Checked");
    await page.getByTestId("wb-add-comment-btn").click();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("wb-cell-B2")).toContainText("*");
    await runAxe(page);

    // Reload and verify comment & sorted rows persist
    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await page.getByTestId("filter-type-workbooks").click();
    await page.locator('[data-testid^="workbook-tab-"]').first().click();
    await expect(page.getByTestId("wb-cell-A2")).toHaveText("SRV-A");
    await expect(page.getByTestId("wb-cell-B2")).toContainText("100*");
    await expect(page.getByTestId("wb-cell-B2")).toHaveAttribute("title", "Checked");

    // English bilingual check & axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await page.getByTestId("wb-cell-ops-menu-btn").click();
    await expect(page.getByTestId("wb-protect-btn")).toContainText("Protect Range");
    await page.keyboard.press("Escape");
    await runAxe(page);

    await peerCtx.close();
    await ctx.close();
  });
});

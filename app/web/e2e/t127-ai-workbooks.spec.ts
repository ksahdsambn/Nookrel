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

interface StoredCellResp {
  raw?: string | null;
  formula?: string | null;
  display_text?: string;
}

test.describe("T127 AI Workbook Operations, Stale Version Conflict, Background Recalc, XLSX Export & Bilingual a11y", () => {
  test("verifies zero-write preview, 409 VERSION_CONFLICT on cell edit after preview, repreview -> commit -> recalc + untouched cell preservation, headless XLSX export readback, bilingual zh-CN/en & axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const adminCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const adminPage = await adminCtx.newPage();
    const page = await ctx.newPage();

    try {
      // 1. Bootstrap admin ONLY to provision an isolated per-spec user & project
      const st0 = await (await adminPage.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        await adminPage.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T127 Team",
            admin_username: "admin",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
      }

      let loggedIn = false;
      for (const candidate of ["admin", "admin127", "admin126", "admin125"]) {
        const res = await adminPage.request.post(`${BASE}/api/v1/auth/login`, {
          data: { identifier: candidate, password: "AdminPassword123!" },
          headers: { origin },
        });
        if (res.status() === 200) {
          loggedIn = true;
          break;
        }
      }
      expect(loggedIn).toBe(true);

      const adminStatus = (await (await adminPage.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
      };
      const adminHeaders = { origin, "X-CSRF-Token": String(adminStatus.csrf_token ?? "") };

      const suf = Date.now().toString().slice(-5);
      const specUser = `e2e127_${suf}`;
      const createUserRes = await adminPage.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: {
          username: specUser,
          password: "SpecPassword123!",
        },
        headers: adminHeaders,
      });
      expect(createUserRes.status(), await createUserRes.text()).toBe(201);
      const createdUserBody = (await createUserRes.json()) as {
        user_uid?: string;
        user?: { user_uid?: string };
      };
      const specUserUid = createdUserBody.user_uid ?? createdUserBody.user?.user_uid ?? "";
      expect(specUserUid).toBeTruthy();

      const projRes = await adminPage.request.post(`${BASE}/api/v1/projects`, {
        data: {
          name: `T127WorkbookProj-${suf}`,
          description: "T127 AI workbook operations & conflict recovery",
          timezone: "Asia/Shanghai",
        },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = (
        (await projRes.json()) as { project: { project_uid: string } }
      ).project.project_uid;

      const addMemberRes = await adminPage.request.post(
        `${BASE}/api/v1/projects/${projectUid}/members`,
        {
          data: {
            subject_uid: specUserUid,
            subject_kind: "human",
            role: "project_admin",
          },
          headers: adminHeaders,
        },
      );
      expect([200, 201]).toContain(addMemberRes.status());

      // Login as specUser, clear must_change_password, re-login, set zh-CN
      const userLoginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: specUser, password: "SpecPassword123!" },
        headers: { origin },
      });
      expect(userLoginRes.status(), await userLoginRes.text()).toBe(200);
      const initStatus = (await (await page.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
      };
      const pwRes = await page.request.post(`${BASE}/api/v1/auth/password/change`, {
        data: {
          current_password: "SpecPassword123!",
          new_password: "SpecPassword456!",
        },
        headers: { origin, "X-CSRF-Token": String(initStatus.csrf_token ?? "") },
      });
      expect(pwRes.status(), await pwRes.text()).toBe(200);

      const reloginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: specUser, password: "SpecPassword456!" },
        headers: { origin },
      });
      expect(reloginRes.status(), await reloginRes.text()).toBe(200);
      const userStatus = (await (await page.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
      };
      const headers = { origin, "X-CSRF-Token": String(userStatus.csrf_token ?? "") };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers,
      });

      // 2. Create workbook & seed initial cells (A1:C3) with formula C2 = B2*2 and untouched row 3
      const wbRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/workbooks`, {
        data: { name: `预算核算表-${suf}` },
        headers,
      });
      expect(wbRes.status(), await wbRes.text()).toBe(201);
      const wbDetail = (
        (await wbRes.json()) as {
          workbook: {
            workbook_uid: string;
            current_version: number;
            active_sheet_uid: string;
          };
        }
      ).workbook;
      const wbUid = wbDetail.workbook_uid;
      const sheetUid = wbDetail.active_sheet_uid;

      const leaseRes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/workbooks/${wbUid}/lease`,
        { headers },
      );
      expect([200, 201]).toContain(leaseRes.status());
      const seedLeaseToken = (
        (await leaseRes.json()) as { lease: { lease_token: string } }
      ).lease.lease_token;

      const seedRes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/workbooks/${wbUid}/cells`,
        {
          data: {
            expected_version: wbDetail.current_version,
            lease_token: seedLeaseToken,
            patches: [
              { sheet_uid: sheetUid, row: 0, col: 0, input: "Item" },
              { sheet_uid: sheetUid, row: 0, col: 1, input: "Amount" },
              { sheet_uid: sheetUid, row: 0, col: 2, input: "Double" },
              { sheet_uid: sheetUid, row: 1, col: 0, input: "Alpha" },
              { sheet_uid: sheetUid, row: 1, col: 1, input: "10" },
              { sheet_uid: sheetUid, row: 1, col: 2, input: "=B2*2" },
              { sheet_uid: sheetUid, row: 2, col: 0, input: "KeepUntouched" },
              { sheet_uid: sheetUid, row: 2, col: 1, input: "999" },
            ],
          },
          headers,
        },
      );
      expect(seedRes.status(), await seedRes.text()).toBe(200);

      // Release seed lease before opening WorkbookEditor so editor cleanly acquires its own lease
      await page.request.delete(
        `${BASE}/api/v1/projects/${projectUid}/workbooks/${wbUid}/lease`,
        { data: { lease_token: seedLeaseToken }, headers },
      );

      async function fetchSheetCells(): Promise<{
        version: number;
        cells: Record<string, StoredCellResp>;
      }> {
        const wbGet = await (
          await page.request.get(`${BASE}/api/v1/projects/${projectUid}/workbooks/${wbUid}`)
        ).json();
        const chGet = (await (
          await page.request.get(
            `${BASE}/api/v1/projects/${projectUid}/workbooks/${wbUid}/chunks?sheet_uid=${encodeURIComponent(sheetUid)}`,
          )
        ).json()) as { chunks: Array<{ cells: Record<string, StoredCellResp> }> };
        const merged: Record<string, StoredCellResp> = {};
        for (const ch of chGet.chunks) {
          Object.assign(merged, ch.cells);
        }
        return { version: wbGet.workbook.current_version, cells: merged };
      }

      const initialSnap = await fetchSheetCells();
      expect(initialSnap.cells["1,1"]?.display_text).toBe("10");

      // 3. Open TablesWorkspace -> open WorkbookEditor -> open AI Workbook Ops panel
      await page.goto(`${BASE}/projects/${projectUid}/tables`);
      await expect(page.getByTestId(`workbook-tab-${wbUid}`)).toBeVisible();
      await page.getByTestId(`workbook-tab-${wbUid}`).click();
      await expect(page.getByTestId("workbook-editor")).toBeVisible();
      await expect(page.getByTestId("wb-ai-ops-open-btn")).toBeVisible();

      await page.getByTestId("wb-ai-ops-open-btn").click();
      await expect(page.getByTestId("ai-wb-ops-panel")).toBeVisible();

      // 4. Preview edit_selection on B2:B2 -> B2=50 (ZERO workbook writes!)
      await page.getByTestId("ai-wb-op-select").selectOption("edit_selection");
      await page.getByTestId("ai-wb-range-input").fill("B2:B2");
      await page.getByTestId("ai-wb-cells-input").fill("B2=50");
      await page.getByTestId("ai-wb-preview-btn").click();

      await expect(page.getByTestId("ai-wb-plan-card")).toBeVisible();
      await expect(page.getByTestId("ai-wb-diff-B2")).toBeVisible();
      await expect(page.getByTestId("ai-wb-bound-version")).toContainText(
        `v${initialSnap.version}`,
      );

      const afterPreviewSnap = await fetchSheetCells();
      expect(afterPreviewSnap.version).toBe(initialSnap.version);
      expect(afterPreviewSnap.cells["1,1"]?.display_text).toBe("10");

      // 5. Modify cell A2 in the editor AFTER preview -> Commit old plan MUST reject 409 VERSION_CONFLICT with zero writes!
      await page.getByTestId("wb-name-box").fill("A2");
      await page.getByTestId("wb-name-box").press("Enter");
      await page.getByTestId("wb-formula-input").fill("AlphaEdited");
      await page.getByTestId("wb-apply-cell-btn").click();
      await expect(page.getByTestId("wb-version-badge")).toContainText(
        String(initialSnap.version + 1),
      );

      await page.getByTestId("ai-wb-commit-btn").click();
      await expect(page.getByTestId("ai-wb-conflict-banner")).toBeVisible();
      await expect(page.getByTestId("ai-wb-conflict-banner")).toContainText("VERSION_CONFLICT");

      // Confirm B2 stayed untouched at 10 (zero writes on 409 conflict)
      const afterConflictSnap = await fetchSheetCells();
      expect(afterConflictSnap.cells["1,1"]?.display_text).toBe("10");

      // 6. Re-preview latest version -> Confirm & Commit -> Recalc + untouched cells preserved!
      await page.getByTestId("ai-wb-repreview-btn").click();
      await expect(page.getByTestId("ai-wb-conflict-banner")).toHaveCount(0);
      await expect(page.getByTestId("ai-wb-bound-version")).toContainText(
        `v${initialSnap.version + 1}`,
      );

      await page.getByTestId("ai-wb-commit-btn").click();
      await expect(page.getByTestId("ai-wb-readback-badge")).toBeVisible();
      await expect(page.getByTestId("ai-wb-untouched-badge")).toBeVisible();
      await expect(page.getByTestId("ai-wb-recalc-badge")).toBeVisible();

      const afterCommitSnap = await fetchSheetCells();
      expect(afterCommitSnap.cells["1,1"]?.display_text).toBe("50");
      expect(afterCommitSnap.cells["1,2"]?.display_text).toBe("100");
      // Untouched row 3 & edited A2 preserved verbatim!
      expect(afterCommitSnap.cells["1,0"]?.display_text).toBe("AlphaEdited");
      expect(afterCommitSnap.cells["2,0"]?.display_text).toBe("KeepUntouched");
      expect(afterCommitSnap.cells["2,1"]?.display_text).toBe("999");

      // 7. Headless XLSX Export & Readback Verification
      await page.getByTestId("ai-wb-export-format-select").selectOption("xlsx");
      await page.getByTestId("ai-wb-export-btn").click();
      await expect(page.getByTestId("ai-wb-export-receipt")).toBeVisible();
      await expect(page.getByTestId("ai-wb-export-verified")).toContainText("导出回读核验通过");
      await expect(page.getByTestId("ai-wb-export-meta")).toContainText(".xlsx");

      // 8. Accessibility audit in zh-CN desktop (1280x900)
      await runAxe(page);

      // 9. Switch specUser to English, reopen Workbook + AI Ops panel, verify bilingual UI & axe 0 violations (desktop + 390x844 narrow)
      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "en" },
        headers,
      });
      await page.goto(`${BASE}/projects/${projectUid}/tables`);
      await page.getByTestId(`workbook-tab-${wbUid}`).click();
      await expect(page.getByTestId("wb-ai-ops-open-btn")).toContainText("AI Workbook Operations");
      await page.getByTestId("wb-ai-ops-open-btn").click();
      await expect(page.getByTestId("ai-wb-ops-panel")).toContainText(
        "AI Workbook Range Edits, Formulas, Styles & Headless Export",
      );
      await expect(page.getByTestId("ai-wb-preview-btn")).toContainText(
        "Preview Changes (Zero Writes)",
      );

      await runAxe(page);

      await page.setViewportSize({ width: 390, height: 844 });
      await runAxe(page);
    } finally {
      await ctx.close();
      await adminCtx.close();
    }
  });
});

import { test, expect } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const isLiveBackend = Boolean(process.env.NOOKREL_E2E_BASE_URL);
const initToken = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

async function runAxe(page: import("@playwright/test").Page) {
  await page.addScriptTag({ content: axeSource });
  const results = await page.evaluate(async () => {
    // @ts-expect-error axe injected globally
    return await window.axe.run();
  });
  expect(results.violations, JSON.stringify(results.violations)).toEqual([]);
}

test.describe("T046 activity feed (reverse order, single batch expansion) & root_admin-only security audit", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("shows batch once with expandable ok/failed items, admin sees audit, regular member isolated", async ({
    browser,
  }) => {
    const adminCtx = await browser.newContext();
    const page = await adminCtx.newPage();

    await page.goto("/");
    await page.fill("#nk-setup-token", initToken);
    await page.fill("#nk-setup-team", "Activity Team");
    await page.fill("#nk-setup-user", "act_admin");
    await page.fill("#nk-setup-pwd", "ActAdminPass!2026");
    await page.getByRole("button", { name: "完成初始化" }).click();
    await page.getByRole("button", { name: "前往登录" }).click();

    await page.fill("#nk-login-id", "act_admin");
    await page.fill("#nk-login-pwd", "ActAdminPass!2026");
    await page.getByRole("button", { name: "登录" }).click();
    await expect(page).toHaveURL(/\/projects$/);

    const origin = new URL(page.url()).origin;
    const csrf = (await (await page.request.get("/api/v1/auth/status")).json()).csrf_token as string;

    // Create member Bob, Shared P1 (with Bob), Secret P2 (without Bob)
    const uResp = await page.request.post("/api/v1/auth/admin/users", {
      headers: { "x-csrf-token": csrf, origin },
      data: { username: "act_bob", password: "ActBobPass!2026" },
    });
    const bobUid = (await uResp.json()).user_uid as string;

    const p1Uid = (
      await (
        await page.request.post("/api/v1/projects", {
          headers: { "x-csrf-token": csrf, origin },
          data: { name: "Shared P1" },
        })
      ).json()
    ).project.project_uid as string;

    await page.request.post(`/api/v1/projects/${p1Uid}/members`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { subject_uid: bobUid, subject_kind: "human", role: "editor" },
    });

    const p2Uid = (
      await (
        await page.request.post("/api/v1/projects", {
          headers: { "x-csrf-token": csrf, origin },
          data: { name: "Secret P2" },
        })
      ).json()
    ).project.project_uid as string;

    // Create tasks in P1 & P2, then run mixed ok+failed batch in P1
    const t1Uid = (
      await (
        await page.request.post(`/api/v1/projects/${p1Uid}/tasks`, {
          headers: { "x-csrf-token": csrf, origin },
          data: { title: "P1 Visible Task" },
        })
      ).json()
    ).task_uid as string;

    await page.request.post(`/api/v1/projects/${p2Uid}/tasks`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { title: "P2 Secret Task" },
    });

    const bat = await (
      await page.request.post(`/api/v1/projects/${p1Uid}/tasks/batch`, {
        headers: { "x-csrf-token": csrf, origin },
        data: { task_uids: [t1Uid, "tsk_missing_xyz"], op: "complete" },
      })
    ).json();
    const batchUid = bat.batch_uid as string;

    // 1. Admin opens /activity -> sees batch ONCE, expands it to see 2 items, opens Security Audit tab
    await page.goto("/activity");
    await expect(page.getByTestId("activity-list")).toBeVisible({ timeout: 10000 });
    await expect(page.getByTestId(`batch-stats-${batchUid}`)).toHaveCount(1);
    await page.getByTestId(`batch-expand-${batchUid}`).click();
    await expect(page.getByTestId(`batch-items-${batchUid}`)).toContainText("tsk_missing_xyz");

    await page.getByTestId("security-audit-tab").click();
    await expect(page.getByTestId("security-audit-list")).toBeVisible();
    await runAxe(page);

    // Switch to English & verify axe-core 0 violations
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await runAxe(page);

    // 2. Regular member Bob opens /activity -> NO Security Audit tab, NO P2 events, /api/v1/security/audit -> 403!
    const bobCtx = await browser.newContext();
    const bobPage = await bobCtx.newPage();
    await bobPage.goto("/");
    await bobPage.fill("#nk-login-id", "act_bob");
    await bobPage.fill("#nk-login-pwd", "ActBobPass!2026");
    await bobPage.getByRole("button", { name: "登录" }).click();
    await expect(bobPage).toHaveURL(/\/projects$/);

    await bobPage.goto("/activity");
    await expect(bobPage.getByTestId("activity-list")).toBeVisible({ timeout: 10000 });
    await expect(bobPage.getByTestId("security-audit-tab")).toHaveCount(0);
    await expect(bobPage.getByTestId("activity-list")).toContainText("Shared P1");
    await expect(bobPage.getByTestId("activity-list")).not.toContainText("Secret P2");

    const auditResp = await bobPage.request.get("/api/v1/security/audit");
    expect(auditResp.status()).toBe(403);

    await bobCtx.close();
    await adminCtx.close();
  });
});

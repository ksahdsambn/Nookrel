import { test, expect } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const isLiveBackend = Boolean(process.env.NOOKREL_E2E_BASE_URL);
const initToken = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

test.describe("T032 unified view states, input preservation, idempotent retry & no cached title leak", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("verifies empty, no_match, offline, error+retry with preserved input & same Idempotency-Key, forbidden, not_found, readonly", async ({
    browser,
  }) => {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();

    // Bootstrap admin and create a regular member
    await page.goto("/");
    await page.fill("#nk-setup-token", initToken);
    await page.fill("#nk-setup-team", "States Team");
    await page.fill("#nk-setup-user", "states_admin");
    await page.fill("#nk-setup-pwd", "StatesAdminPass!2026");
    await page.getByRole("button", { name: "完成初始化" }).click();
    await page.getByRole("button", { name: "前往登录" }).click();

    await page.fill("#nk-login-id", "states_admin");
    await page.fill("#nk-login-pwd", "StatesAdminPass!2026");
    await page.getByRole("button", { name: "登录" }).click();
    await expect(page).toHaveURL(/\/projects$/);

    // Create a normal member via /account admin panel
    await page.goto("/account");
    await page.fill("#nk-adm-user", "regular_member");
    await page.fill("#nk-adm-pwd", "RegularMemberPass!2026");
    await page.getByRole("button", { name: "创建成员" }).click();
    await expect(page.getByText("成员已创建：regular_member")).toBeVisible();

    // Sign out admin, sign in regular_member
    await page.getByTestId("logout-single").first().click();
    await page.fill("#nk-login-id", "regular_member");
    await page.fill("#nk-login-pwd", "RegularMemberPass!2026");
    await page.getByRole("button", { name: "登录" }).click();
    await expect(page).toHaveURL(/\/projects$/);

    // 1. Empty state -> No-match state when filter typed
    await expect(page.getByTestId("view-state-empty")).toBeVisible();
    await page.getByTestId("section-filter-input").fill("non-existent-item");
    await expect(page.getByTestId("view-state-no_match")).toBeVisible();

    // 2. Forbidden state: regular_member navigates to /admin -> NO cached title leaked
    await page.goto("/admin");
    await expect(page.getByTestId("view-state-forbidden")).toBeVisible();
    await expect(page.getByText("Cached Sample Resource")).toHaveCount(0);

    // 3. Not-found / deleted state: /projects/detail/missing -> NO cached title leaked
    await page.goto("/projects/detail/missing");
    await expect(page.getByTestId("view-state-not_found")).toBeVisible();
    await expect(page.getByText("Cached Sample Resource")).toHaveCount(0);

    // 4. Readonly state: /projects/detail/readonly
    await page.goto("/projects/detail/readonly");
    await expect(page.getByTestId("view-state-readonly")).toBeVisible();

    // 5. Offline + failure preserves input + Retry reuses exact same Idempotency-Key
    await page.goto("/mine");
    await page.getByTestId("tz-input").fill("Asia/Shanghai");

    const seenIdemKeys: string[] = [];
    let failOnce = true;
    await page.route("**/api/v1/preferences", async (route) => {
      if (route.request().method() === "POST") {
        const key = route.request().headers()["idempotency-key"] ?? "";
        seenIdemKeys.push(key);
        if (failOnce) {
          failOnce = false;
          await route.abort("failed");
          return;
        }
      }
      await route.continue();
    });

    await page.getByTestId("save-pref-btn").click();
    await expect(page.getByTestId("view-state-error")).toBeVisible();
    // Input was NOT swallowed!
    await expect(page.getByTestId("tz-input")).toHaveValue("Asia/Shanghai");

    // Click Retry -> succeeds with the EXACT same Idempotency-Key
    await page.getByTestId("view-state-retry").click();
    await expect(page.getByTestId("pref-saved-notice")).toBeVisible();
    expect(seenIdemKeys.length).toBe(2);
    expect(seenIdemKeys[0]).not.toBe("");
    expect(seenIdemKeys[1]).toBe(seenIdemKeys[0]);

    // 6. Real offline mode via context.setOffline(true)
    await ctx.setOffline(true);
    await expect(page.getByTestId("view-state-offline").first()).toBeVisible();
    await ctx.setOffline(false);

    // 7. Bilingual check & 0 axe-core violations
    await page.addScriptTag({ content: axeSource });
    const zhA11y = await page.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(zhA11y.violations).toEqual([]);

    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    const enA11y = await page.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(enA11y.violations).toEqual([]);

    await ctx.close();
  });
});

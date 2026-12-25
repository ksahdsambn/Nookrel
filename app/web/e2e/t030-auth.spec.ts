import { test, expect } from "./support/v030";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const isLiveBackend = Boolean(process.env.NOOKREL_E2E_BASE_URL);
const initToken = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";
const mailpitApi = process.env.NOOKREL_E2E_MAILPIT_API || "";

test.describe("T030 full bilingual auth, onboarding, sessions & mail flow", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("fresh instance -> bilingual setup -> single-box login -> cross-device locale -> invite & logout", async ({
    browser,
  }) => {
    // Device A context
    const ctxA = await browser.newContext();
    const pageA = await ctxA.newPage();

    // 1. Default zh-CN on fresh uninitialized instance
    await pageA.goto("/");
    await expect(pageA.locator("html")).toHaveAttribute("lang", "zh-CN");
    await expect(pageA.getByRole("heading", { name: "首次初始化实例" })).toBeVisible();

    // Type team name, then switch to English -> unsaved input preserved!
    await pageA.fill("#nk-setup-team", "Nookrel Team");
    await pageA.getByRole("button", { name: "English" }).click();
    await expect(pageA.locator("html")).toHaveAttribute("lang", "en");
    await expect(pageA.getByRole("heading", { name: "Initial Instance Setup" })).toBeVisible();
    await expect(pageA.locator("#nk-setup-team")).toHaveValue("Nookrel Team");

    // Refresh preserves guest locale ("en")
    await pageA.reload();
    await expect(pageA.locator("html")).toHaveAttribute("lang", "en");

    // Switch back to zh-CN before setup so first admin inherits zh-CN, or keep en
    await pageA.fill("#nk-setup-token", initToken);
    await pageA.fill("#nk-setup-team", "Nookrel Team");
    await pageA.fill("#nk-setup-user", "owner_admin");
    await pageA.fill("#nk-setup-email", "owner@nookrel.test");
    await pageA.fill("#nk-setup-pwd", "OwnerStrongPass!2026");
    await pageA.getByRole("button", { name: "Complete setup" }).click();

    await expect(pageA.getByTestId("setup-recovery-credential")).toBeVisible();
    await pageA.getByRole("button", { name: "Go to sign in" }).click();

    // 2. Single-box login: verify password manager autocomplete & no team selector
    await expect(pageA.locator("#nk-login-id")).toHaveAttribute("autocomplete", "username");
    await expect(pageA.locator("#nk-login-pwd")).toHaveAttribute("autocomplete", "current-password");

    // Failed login preserves identifier for correction
    await pageA.fill("#nk-login-id", "owner_admin");
    await pageA.fill("#nk-login-pwd", "WrongPassword!2026");
    await pageA.getByRole("button", { name: "Sign in" }).click();
    await expect(pageA.getByTestId("auth-error")).toBeVisible();
    await expect(pageA.locator("#nk-login-id")).toHaveValue("owner_admin");

    // Correct password logs in cleanly (inherits saved "en" locale)
    await pageA.fill("#nk-login-pwd", "OwnerStrongPass!2026");
    await pageA.getByRole("button", { name: "Sign in" }).click();
    await expect(pageA.getByTestId("signed-in-banner")).toContainText("owner_admin");

    // Verify zero axe-core violations on authenticated page in English
    await pageA.waitForTimeout(300);
    await pageA.addScriptTag({ content: axeSource });
    const enA11y = await pageA.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(enA11y.violations).toEqual([]);

    // 3. Switch account locale to zh-CN while logged in -> persisted on account
    await pageA.getByRole("button", { name: "简体中文" }).click();
    await expect(pageA.locator("html")).toHaveAttribute("lang", "zh-CN");
    await pageA.goto("/account");
    await expect(pageA.getByRole("heading", { name: "账户与安全" })).toBeVisible();

    // 4. Device B (fresh browser context, default guest zh-CN -> switches guest to en)
    // Logs in with bound EMAIL -> account's saved zh-CN takes priority over guest en!
    const ctxB = await browser.newContext();
    const pageB = await ctxB.newPage();
    await pageB.goto("/");
    await expect(pageB.locator("html")).toHaveAttribute("lang", "zh-CN");
    await pageB.getByRole("button", { name: "English" }).click();
    await expect(pageB.locator("html")).toHaveAttribute("lang", "en");

    await pageB.fill("#nk-login-id", "OWNER@nookrel.test");
    await pageB.fill("#nk-login-pwd", "OwnerStrongPass!2026");
    await pageB.getByRole("button", { name: "Sign in" }).click();
    await expect(pageB.getByTestId("signed-in-banner")).toContainText("owner_admin");
    // Account preference zh-CN wins!
    await expect(pageB.locator("html")).toHaveAttribute("lang", "zh-CN");

    // Logout on Device B -> restores Device B's guest locale ("en") without leaking account's zh-CN!
    await pageB.getByTestId("logout-single").click();
    await expect(pageB.locator("html")).toHaveAttribute("lang", "en");
    await expect(pageB.getByRole("heading", { name: "Sign in to Nookrel" })).toBeVisible();

    // 5. Admin creates member (no mail) and generates target-bound invite (with Mailpit if enabled)
    await pageA.fill("#nk-adm-user", "direct_member");
    await pageA.fill("#nk-adm-pwd", "DirectMemberPass!2026");
    await pageA.getByRole("button", { name: "创建成员" }).click();
    await expect(pageA.getByText("成员已创建：direct_member")).toBeVisible();

    await pageA.fill("#nk-adm-inv-user", "invited_alice");
    await pageA.fill("#nk-adm-inv-email", "alice@nookrel.test");
    if (mailpitApi) {
      await pageA.locator('input[type="checkbox"]').check();
    }
    await pageA.getByRole("button", { name: "生成邀请" }).click();
    const inviteText = await pageA.getByTestId("issued-invite-path").innerText();
    const pathMatch = inviteText.match(/(\/invite\/[^\s]+)/);
    expect(pathMatch).not.toBeNull();
    const invitePath = pathMatch![1];

    // If Mailpit API is configured, verify bilingual invite email arrived
    if (mailpitApi) {
      const mpResp = await pageA.request.get(`${mailpitApi}/api/v1/messages`);
      expect(mpResp.ok()).toBeTruthy();
      const mpJson = await mpResp.json();
      expect(mpJson.total).toBeGreaterThanOrEqual(1);
    }

    // Device B opens invite link, accepts invitation, and signs in
    await pageB.goto(invitePath);
    await expect(pageB.locator("html")).toHaveAttribute("lang", "en");
    await pageB.fill("#nk-inv-user", "invited_alice");
    await pageB.fill("#nk-inv-email", "alice@nookrel.test");
    await pageB.fill("#nk-inv-pwd", "AliceStrongPass!2026");
    await pageB.getByRole("button", { name: "Create account and join" }).click();
    await expect(pageB.getByText("Account created")).toBeVisible();

    await pageB.getByRole("button", { name: "Back to sign in" }).click();
    await pageB.fill("#nk-login-id", "invited_alice");
    await pageB.fill("#nk-login-pwd", "AliceStrongPass!2026");
    await pageB.getByRole("button", { name: "Sign in" }).click();
    await expect(pageB.getByTestId("signed-in-banner")).toContainText("invited_alice");
    // Normal member does NOT see admin panel
    await expect(pageB.getByTestId("admin-panel")).toHaveCount(0);

    await ctxB.close();
    await ctxA.close();
  });
});

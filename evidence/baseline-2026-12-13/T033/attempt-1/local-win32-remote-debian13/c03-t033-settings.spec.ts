import { test, expect } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const isLiveBackend = Boolean(process.env.NOOKREL_E2E_BASE_URL);
const initToken = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

test.describe("T033 avatar, personal preferences, team roles, create-project permission & security settings", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("dual-device role change takes effect immediately; member cannot access admin settings via direct URL", async ({
    browser,
  }) => {
    const ctxAdmin = await browser.newContext();
    const pageAdmin = await ctxAdmin.newPage();

    // Bootstrap admin & login
    await pageAdmin.goto("/");
    await pageAdmin.fill("#nk-setup-token", initToken);
    await pageAdmin.fill("#nk-setup-team", "Roles Team");
    await pageAdmin.fill("#nk-setup-user", "team_admin");
    await pageAdmin.fill("#nk-setup-pwd", "TeamAdminPass!2026");
    await pageAdmin.getByRole("button", { name: "完成初始化" }).click();
    await pageAdmin.getByRole("button", { name: "前往登录" }).click();

    await pageAdmin.fill("#nk-login-id", "team_admin");
    await pageAdmin.fill("#nk-login-pwd", "TeamAdminPass!2026");
    await pageAdmin.getByRole("button", { name: "登录" }).click();
    await expect(pageAdmin).toHaveURL(/\/projects$/);

    // Create a normal member
    await pageAdmin.goto("/account");
    await pageAdmin.fill("#nk-adm-user", "dev_member");
    await pageAdmin.fill("#nk-adm-pwd", "DevMemberPass!2026");
    await pageAdmin.getByRole("button", { name: "创建成员" }).click();
    await expect(pageAdmin.getByText("成员已创建：dev_member")).toBeVisible();

    // Device B: login as dev_member
    const ctxMember = await browser.newContext();
    const pageMember = await ctxMember.newPage();
    await pageMember.goto("/");
    await pageMember.fill("#nk-login-id", "dev_member");
    await pageMember.fill("#nk-login-pwd", "DevMemberPass!2026");
    await pageMember.getByRole("button", { name: "登录" }).click();
    await expect(pageMember).toHaveURL(/\/projects$/);

    // 1. Member updates avatar initials on /settings/profile -> header avatar updates & persists on reload
    await pageMember.goto("/settings/profile");
    await pageMember.getByTestId("avatar-initials-input").fill("DM");
    await pageMember.getByTestId("save-profile-btn").click();
    await expect(pageMember.getByTestId("settings-info")).toBeVisible();
    await expect(pageMember.getByTestId("tool-avatar")).toContainText("DM");
    await pageMember.reload();
    await expect(pageMember.getByTestId("tool-avatar")).toContainText("DM");

    // 2. Member does NOT see members tab and direct URL /settings/members shows forbidden
    await expect(pageMember.getByTestId("settings-tab-members")).toHaveCount(0);
    await pageMember.goto("/settings/members");
    await expect(pageMember.getByTestId("view-state-forbidden")).toBeVisible();

    // 3. Admin promotes dev_member to root_admin -> Member refreshes /settings/members -> immediately works as root_admin!
    await pageAdmin.goto("/settings/members");
    await expect(pageAdmin.getByTestId("member-row-dev_member")).toBeVisible();
    await pageAdmin.getByTestId("promote-dev_member").click();
    await expect(pageAdmin.getByTestId("settings-info")).toBeVisible();

    await pageMember.reload();
    await expect(pageMember.getByTestId("settings-members-list")).toBeVisible();

    // 4. Admin demotes dev_member back to member -> privileged session is revoked immediately;
    // re-login on Device B has member role and /settings/members is forbidden!
    await pageAdmin.getByTestId("demote-dev_member").click();
    await expect(pageAdmin.getByTestId("promote-dev_member")).toBeVisible();

    await pageMember.reload();
    await expect(pageMember.getByTestId("login-form")).toBeVisible();
    await pageMember.fill("#nk-login-id", "dev_member");
    await pageMember.fill("#nk-login-pwd", "DevMemberPass!2026");
    await pageMember.getByRole("button", { name: "登录" }).click();
    await expect(pageMember).toHaveURL(/\/projects$/);
    await pageMember.goto("/settings/members");
    await expect(pageMember.getByTestId("view-state-forbidden")).toBeVisible();

    // 5. Bilingual & axe-core 0 violations on settings page
    await pageAdmin.addScriptTag({ content: axeSource });
    const zhA11y = await pageAdmin.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(zhA11y.violations).toEqual([]);

    await pageAdmin.getByTestId("tool-avatar").click();
    await pageAdmin.getByRole("button", { name: "English" }).click();
    await expect(pageAdmin.locator("html")).toHaveAttribute("lang", "en");
    const enA11y = await pageAdmin.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(enA11y.violations).toEqual([]);

    await ctxMember.close();
    await ctxAdmin.close();
  });
});

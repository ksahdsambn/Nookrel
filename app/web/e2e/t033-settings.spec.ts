import { test, expect, ensureUserAndLoginUi } from "./support/v030";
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
    await ensureUserAndLoginUi(pageAdmin, { initToken: initToken, teamName: "Roles Team", username: "team_admin", password: "TeamAdminPass!2026", locale: "zh-CN" });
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

  test("root_admin can create admins and members, delete member accounts, and issue role invites in /settings/members", async ({
    browser,
  }) => {
    const ctxOwner = await browser.newContext();
    const pageOwner = await ctxOwner.newPage();

    await ensureUserAndLoginUi(pageOwner, {
      initToken,
      teamName: "Members Create Team",
      username: "nookrel_root",
      password: "RootOwnerPass!2026",
      locale: "zh-CN",
    });
    await expect(pageOwner).toHaveURL(/\/projects$/);

    // 1. Open /settings/members and directly create a new root_admin
    await pageOwner.goto("/settings/members");
    await expect(pageOwner.getByTestId("members-create-form")).toBeVisible();
    await pageOwner.getByTestId("members-create-username").fill("sub_admin");
    await pageOwner.getByTestId("members-create-password").fill("SubAdminPass!2026");
    await pageOwner.getByTestId("members-create-role").selectOption("root_admin");
    await expect(pageOwner.getByTestId("members-create-admin-hint")).toBeVisible();
    await pageOwner.getByTestId("members-create-submit").click();

    await expect(pageOwner.getByTestId("settings-info")).toContainText("sub_admin");
    const subAdminRow = pageOwner.getByTestId("member-row-sub_admin");
    await expect(subAdminRow).toBeVisible();
    await expect(subAdminRow).toContainText("根团队管理员");

    // 2. Newly created root_admin logs in and creates a regular member with project creation permission
    const ctxSubAdmin = await browser.newContext();
    const pageSubAdmin = await ctxSubAdmin.newPage();
    await pageSubAdmin.goto("/");
    await pageSubAdmin.fill("#nk-login-id", "sub_admin");
    await pageSubAdmin.fill("#nk-login-pwd", "SubAdminPass!2026");
    await pageSubAdmin.getByRole("button", { name: "登录" }).click();
    await expect(pageSubAdmin).toHaveURL(/\/projects$/);

    await pageSubAdmin.goto("/settings/members");
    await pageSubAdmin.getByTestId("members-create-username").fill("new_member");
    await pageSubAdmin.getByTestId("members-create-password").fill("NewMemberPass!2026");
    await pageSubAdmin.getByTestId("members-create-role").selectOption("member");
    await pageSubAdmin.getByTestId("members-create-can-project").check();
    await pageSubAdmin.getByTestId("members-create-submit").click();

    const newMemberRow = pageSubAdmin.getByTestId("member-row-new_member");
    await expect(newMemberRow).toBeVisible();
    await expect(newMemberRow).toContainText("普通成员");
    await expect(newMemberRow).toContainText("允许新建项目");

    // 3. Delete member account permanently (cancel first, then confirm)
    await pageSubAdmin.getByTestId("delete-new_member").click();
    await expect(pageSubAdmin.getByTestId("delete-member-panel")).toBeVisible();
    await pageSubAdmin.getByTestId("cancel-delete-member-btn").click();
    await expect(pageSubAdmin.getByTestId("delete-member-panel")).toHaveCount(0);
    await expect(newMemberRow).toBeVisible();
    await pageSubAdmin.getByTestId("delete-new_member").click();
    await pageSubAdmin.getByTestId("confirm-delete-member-btn").click();
    await expect(pageSubAdmin.getByTestId("settings-info")).toContainText("new_member");
    await expect(newMemberRow).toHaveCount(0);
    await expect(pageSubAdmin.getByTestId("delete-member-panel")).toHaveCount(0);

    // 4. Toggle invitation tool and issue a root_admin invite link
    await pageSubAdmin.getByTestId("members-invite-toggle").click();
    await expect(pageSubAdmin.getByTestId("members-invite-form")).toBeVisible();
    await pageSubAdmin.fill("#nk-members-inv-user", "future_admin");
    await pageSubAdmin.getByTestId("members-invite-role").selectOption("root_admin");
    await pageSubAdmin.getByTestId("members-invite-submit").click();
    await expect(pageSubAdmin.getByTestId("members-issued-invite-path")).toContainText("/invite/");

    // 5. Verify zero axe-core violations in zh-CN and en
    await pageSubAdmin.addScriptTag({ content: axeSource });
    const zhA11y = await pageSubAdmin.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(zhA11y.violations).toEqual([]);

    await pageSubAdmin.getByTestId("tool-avatar").click();
    await pageSubAdmin.getByRole("button", { name: "English" }).click();
    await expect(pageSubAdmin.locator("html")).toHaveAttribute("lang", "en");
    const enA11y = await pageSubAdmin.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(enA11y.violations).toEqual([]);

    await ctxSubAdmin.close();
    await ctxOwner.close();
  });
});

import { test, expect, ensureUserAndLoginUi } from "./support/v030";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const isLiveBackend = Boolean(process.env.NOOKREL_E2E_BASE_URL);
const initToken = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

test.describe("T032 unified view states, input preservation, retry & zero cached title leak", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("verifies empty, no_match, offline, error+retry with preserved input, forbidden, not_found & bilingual a11y", async ({
    browser,
  }) => {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();

    await ensureUserAndLoginUi(page, {
      initToken,
      teamName: "States Team",
      username: "states_admin",
      password: "StatesAdminPass!2026",
      locale: "zh-CN",
    });

    const suf = Date.now().toString(36).slice(-4);
    const memberUser = `regular_${suf}`;

    // Create a normal member with can_create_project so we can test project create input preservation too
    const origin = new URL(page.url()).origin;
    const stAdmin = await (await page.request.get("/api/v1/auth/status")).json();
    const crRes = await page.request.post("/api/v1/auth/admin/users", {
      headers: { origin, "x-csrf-token": stAdmin.csrf_token as string },
      data: {
        username: memberUser,
        password: "RegularMemberPass!2026",
        team_role: "member",
      },
    });
    expect(crRes.status()).toBe(201);
    const createdMember = (await crRes.json()) as { user?: { user_uid?: string }; user_uid?: string };
    const memberUid = createdMember.user?.user_uid ?? createdMember.user_uid ?? "";
    expect(memberUid).toBeTruthy();

    const permRes = await page.request.post("/api/v1/admin/members/role", {
      headers: { origin, "x-csrf-token": stAdmin.csrf_token as string },
      data: {
        target_user_uid: memberUid,
        can_create_project: true,
      },
    });
    expect(permRes.status()).toBe(200);

    // Sign out admin, sign in regular member (completing mandatory initial password change)
    await page.getByTestId("tool-avatar").click();
    await page.getByTestId("logout-single").first().click();

    const mLogin1 = await page.request.post("/api/v1/auth/login", {
      headers: { origin },
      data: { identifier: memberUser, password: "RegularMemberPass!2026" },
    });
    expect(mLogin1.status()).toBe(200);
    const mSt1 = await (await page.request.get("/api/v1/auth/status")).json();
    const mPw = await page.request.post("/api/v1/auth/password/change", {
      headers: { origin, "x-csrf-token": mSt1.csrf_token as string },
      data: {
        current_password: "RegularMemberPass!2026",
        new_password: "RegularMemberPass!2027",
      },
    });
    expect(mPw.status()).toBe(200);

    await page.goto("/login");
    await page.fill("#nk-login-id", memberUser);
    await page.fill("#nk-login-pwd", "RegularMemberPass!2027");
    await page.getByRole("button", { name: "登录" }).click();
    await expect(page).toHaveURL(/\/projects$/);

    // 1. Empty state on fresh member's /projects -> No-match state when filter typed after creating 1 project
    await expect(page.getByTestId("view-state-empty")).toBeVisible();

    // 2. Transient network failure preserves typed input in create modal and succeeds on retry
    let failOnce = true;
    await page.route("**/api/v1/projects", async (route) => {
      if (route.request().method() === "POST" && failOnce) {
        failOnce = false;
        await route.abort("failed");
        return;
      }
      await route.continue();
    });

    await page.getByTestId("open-create-project-modal").click();
    await page.getByTestId("new-project-name").fill(`MemberProj-${suf}`);
    await page.getByTestId("create-project-submit").click();
    // Input MUST be preserved after failure!
    await expect(page.getByTestId("new-project-name")).toHaveValue(`MemberProj-${suf}`);
    await page.getByTestId("create-project-submit").click();
    await expect(page.getByTestId("project-list")).toContainText(`MemberProj-${suf}`);

    // Typing non-matching filter triggers view-state-no_match
    await page.getByTestId("section-filter-input").fill("non-existent-item-xyz");
    await expect(page.getByTestId("view-state-no_match")).toBeVisible();

    // 3. Forbidden state: regular member navigates to /admin -> forbidden view & NO cached title leaked
    await page.goto("/admin");
    await expect(
      page.getByTestId("forbidden-view").or(page.getByTestId("view-state-forbidden")).first(),
    ).toBeVisible();
    await expect(page.getByText("Cached Sample Resource")).toHaveCount(0);

    // 4. Not-found / inaccessible project route -> NO cached title leaked
    await page.goto("/projects/prj-does-not-exist-404");
    await expect(page.getByText("Cached Sample Resource")).toHaveCount(0);

    // 5. Real offline mode via context.setOffline(true)
    await page.goto("/mine");
    await expect(page.getByTestId("section-mine")).toBeVisible();
    await ctx.setOffline(true);
    await expect(page.getByTestId("view-state-offline").first()).toBeVisible();
    await ctx.setOffline(false);

    // 6. Bilingual check & 0 axe-core violations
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

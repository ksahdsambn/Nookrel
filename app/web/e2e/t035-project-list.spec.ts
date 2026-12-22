import { test, expect } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const isLiveBackend = Boolean(process.env.NOOKREL_E2E_BASE_URL);
const initToken = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

test.describe("T035 project starring, groups, search, recent, card/list toggle & personal sort", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("two users independently star & sort projects; unauthorized projects excluded from count", async ({
    browser,
  }) => {
    const ctxAdmin = await browser.newContext();
    const pageAdmin = await ctxAdmin.newPage();

    await pageAdmin.goto("/");
    await pageAdmin.fill("#nk-setup-token", initToken);
    await pageAdmin.fill("#nk-setup-team", "List Team");
    await pageAdmin.fill("#nk-setup-user", "l_admin");
    await pageAdmin.fill("#nk-setup-pwd", "ListAdminPass!2026");
    await pageAdmin.getByRole("button", { name: "完成初始化" }).click();
    await pageAdmin.getByRole("button", { name: "前往登录" }).click();

    await pageAdmin.fill("#nk-login-id", "l_admin");
    await pageAdmin.fill("#nk-login-pwd", "ListAdminPass!2026");
    await pageAdmin.getByRole("button", { name: "登录" }).click();
    await expect(pageAdmin).toHaveURL(/\/projects$/);

    // Create 3 projects in groups
    for (const [nm, grp] of [
      ["Alpha", "Core"],
      ["Beta", "Ops"],
      ["SecretGamma", "Private"],
    ]) {
      await pageAdmin.getByTestId("open-create-project-modal").click();
      await pageAdmin.getByTestId("new-project-name").fill(nm);
      await pageAdmin.getByTestId("new-project-group").fill(grp);
      await pageAdmin.getByTestId("create-project-submit").click();
      await expect(pageAdmin.getByTestId("projects-info")).toContainText(nm);
    }
    await expect(pageAdmin.getByTestId("projects-count")).toContainText("3");

    // Get Alpha & Beta UIDs and grant member_u access ONLY to Alpha & Beta
    const listResp = await pageAdmin.request.get("/api/v1/projects");
    const listJson = await listResp.json();
    const alpha = listJson.projects.find((p: any) => p.name === "Alpha");
    const beta = listJson.projects.find((p: any) => p.name === "Beta");

    const statusJson = await (await pageAdmin.request.get("/api/v1/auth/status")).json();
    const csrf = statusJson.csrf_token;
    const baseUrl = new URL(pageAdmin.url()).origin;
    const mRes = await pageAdmin.request.post("/api/v1/auth/admin/users", {
      headers: { "X-CSRF-Token": csrf, Origin: baseUrl },
      data: { username: "member_u", password: "MemberUPass!2026" },
    });
    const mUser = await mRes.json();
    for (const p of [alpha, beta]) {
      await pageAdmin.request.post(`/api/v1/projects/${p.project_uid}/members`, {
        headers: { "X-CSRF-Token": csrf, Origin: baseUrl },
        data: { subject_uid: mUser.user_uid, role: "editor" },
      });
    }

    // Admin stars Alpha
    await pageAdmin.getByTestId(`star-${alpha.project_uid}`).click();
    await expect(pageAdmin.getByTestId("starred-projects-section")).toContainText("Alpha");

    // Member logs in -> sees count = 2 (SecretGamma NOT counted!), stars Beta, switches to List mode
    const ctxMem = await browser.newContext();
    const pageMem = await ctxMem.newPage();
    await pageMem.goto("/");
    await pageMem.fill("#nk-login-id", "member_u");
    await pageMem.fill("#nk-login-pwd", "MemberUPass!2026");
    await pageMem.getByRole("button", { name: "登录" }).click();
    await expect(pageMem).toHaveURL(/\/projects$/);
    await expect(pageMem.getByTestId("projects-count")).toContainText("2");
    await expect(pageMem.getByText("SecretGamma")).toHaveCount(0);

    await pageMem.getByTestId(`star-${beta.project_uid}`).click();
    await expect(pageMem.getByTestId("starred-projects-section")).toContainText("Beta");
    await expect(pageMem.getByTestId("starred-projects-section")).not.toContainText("Alpha");

    // Switch Card <-> List mode & filter by group
    await pageMem.getByTestId("view-mode-list").click();
    await expect(pageMem.getByTestId("project-list")).toHaveAttribute("data-view-mode", "list");
    await pageMem.getByTestId("group-filter-select").selectOption("Core");
    await expect(pageMem.locator('[data-testid="project-list"] li')).toHaveCount(1);
    await pageMem.getByTestId("group-filter-select").selectOption("");

    // Reload both -> Admin still has Alpha starred only; Member still has Beta starred only
    await pageAdmin.reload();
    await expect(pageAdmin.getByTestId("starred-projects-section")).toContainText("Alpha");
    await expect(pageAdmin.getByTestId("starred-projects-section")).not.toContainText("Beta");

    await pageMem.reload();
    await expect(pageMem.getByTestId("starred-projects-section")).toContainText("Beta");
    await expect(pageMem.getByTestId("project-list")).toHaveAttribute("data-view-mode", "list");

    // Bilingual + axe-core 0 violations
    await pageMem.addScriptTag({ content: axeSource });
    const zhA11y = await pageMem.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(zhA11y.violations).toEqual([]);

    await pageMem.getByTestId("tool-avatar").click();
    await pageMem.getByRole("button", { name: "English" }).click();
    await expect(pageMem.locator("html")).toHaveAttribute("lang", "en");
    const enA11y = await pageMem.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(enA11y.violations).toEqual([]);

    await ctxMem.close();
    await ctxAdmin.close();
  });
});

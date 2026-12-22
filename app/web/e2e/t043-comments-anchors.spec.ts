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

test.describe("T043 comments, replies, edit/delete, watch, and invalidated location anchors", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("posts anchored comment, replies, edits, shows invalidated anchor notice, soft-deletes keeping reply & passes zh-CN/en a11y", async ({
    browser,
  }) => {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();

    await page.goto("/");
    await page.fill("#nk-setup-token", initToken);
    await page.fill("#nk-setup-team", "Comment Team");
    await page.fill("#nk-setup-user", "cmt_owner");
    await page.fill("#nk-setup-pwd", "CmtOwnerPass!2026");
    await page.getByRole("button", { name: "完成初始化" }).click();
    await page.getByRole("button", { name: "前往登录" }).click();

    await page.fill("#nk-login-id", "cmt_owner");
    await page.fill("#nk-login-pwd", "CmtOwnerPass!2026");
    await page.getByRole("button", { name: "登录" }).click();
    await expect(page).toHaveURL(/\/projects$/);

    const origin = new URL(page.url()).origin;
    const statusJson = await (await page.request.get("/api/v1/auth/status")).json();
    const csrf = statusJson.csrf_token as string;

    await page.getByTestId("open-create-project-modal").click();
    await page.getByTestId("new-project-name").fill("T043 Comment Project");
    await page.getByTestId("create-project-submit").click();
    await expect(page.getByTestId("projects-info")).toBeVisible();

    const listJson = await (await page.request.get("/api/v1/projects")).json();
    const puid = listJson.projects[0].project_uid as string;
    await page.goto(`/projects/${puid}/tasks`);
    await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 10000 });

    // Create task and open its detail panel
    await page.getByTestId("new-task-title").fill("Discussion Task");
    await page.getByTestId("create-task-btn").click();
    await expect(page.getByTestId("task-comments-section")).toBeVisible();

    const wsJson = await (await page.request.get(`/api/v1/projects/${puid}/tasks/workspace`)).json();
    const tuid = wsJson.tasks[0].task_uid as string;

    // Watch task
    await page.getByTestId("toggle-watch-btn").click();
    await expect(page.getByTestId("toggle-watch-btn")).toHaveAttribute("aria-pressed", "true");

    // Post anchored comment
    await page.getByTestId("comment-body-input").fill("Check section A");
    await page.getByTestId("comment-anchor-ref").fill("sec-A");
    await page.getByTestId("comment-anchor-quote").fill("Budget table row 3");
    await page.getByTestId("comment-submit-btn").click();
    await expect(page.getByTestId("comments-list")).toContainText("Check section A");
    await expect(page.getByTestId("comments-list")).toContainText("Budget table row 3");

    const thJson = await (
      await page.request.get(`/api/v1/projects/${puid}/comments?resource_type=task&resource_uid=${tuid}`)
    ).json();
    const c1Uid = thJson.comments[0].comment_uid as string;

    // Reply to c1
    await page.getByTestId(`comment-reply-btn-${c1Uid}`).click();
    await page.getByTestId("comment-body-input").fill("Reply confirmed");
    await page.getByTestId("comment-submit-btn").click();
    await expect(page.getByTestId("comments-list")).toContainText("Reply confirmed");

    // Edit c1
    await page.getByTestId(`comment-edit-btn-${c1Uid}`).click();
    await page.getByTestId(`comment-edit-input-${c1Uid}`).fill("Check section A (edited)");
    await page.getByTestId(`comment-save-edit-${c1Uid}`).click();
    await expect(page.getByTestId(`comment-body-${c1Uid}`)).toHaveText("Check section A (edited)");

    // Invalidate anchor sec-A via API -> reload -> invalidation notice & quote preserved!
    const invResp = await page.request.post(`/api/v1/projects/${puid}/comments/anchors/invalidate`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { resource_type: "task", resource_uid: tuid, anchor_ref: "sec-A", reason: "target_deleted" },
    });
    expect(invResp.status()).toBe(200);

    await page.reload({ waitUntil: "networkidle" });
    await page.getByRole("button", { name: "Discussion Task" }).click();
    await expect(page.getByTestId(`anchor-invalid-${c1Uid}`)).toBeVisible();
    await expect(page.getByTestId(`comment-anchor-${c1Uid}`)).toContainText("Budget table row 3");

    // Soft-delete c1 -> tombstone shown, reply still visible!
    await page.getByTestId(`comment-delete-btn-${c1Uid}`).click();
    await expect(page.getByTestId(`comment-deleted-${c1Uid}`)).toBeVisible();
    await expect(page.getByTestId("comments-list")).toContainText("Reply confirmed");

    // zh-CN & en axe-core 0 violations
    await runAxe(page);
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await runAxe(page);

    await ctx.close();
  });
});

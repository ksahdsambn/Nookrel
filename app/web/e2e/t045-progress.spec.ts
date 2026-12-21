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

test.describe("T045 PRD 5.2 progress metrics, card backfill, manual health/progress & bilingual a11y", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("matches project card metrics with progress detail, shows no-tasks state, updates manual progress & passes zh-CN/en a11y", async ({
    browser,
  }) => {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();

    await page.goto("/");
    await page.fill("#nk-setup-token", initToken);
    await page.fill("#nk-setup-team", "Progress Team");
    await page.fill("#nk-setup-user", "prg_owner");
    await page.fill("#nk-setup-pwd", "PrgOwnerPass!2026");
    await page.getByRole("button", { name: "完成初始化" }).click();
    await page.getByRole("button", { name: "前往登录" }).click();

    await page.fill("#nk-login-id", "prg_owner");
    await page.fill("#nk-login-pwd", "PrgOwnerPass!2026");
    await page.getByRole("button", { name: "登录" }).click();
    await expect(page).toHaveURL(/\/projects$/);

    const origin = new URL(page.url()).origin;
    const stJson = await (await page.request.get("/api/v1/auth/status")).json();
    const csrf = stJson.csrf_token as string;

    // Create Project A (0 tasks) and Project B (3 top tasks: 2 done + 1 open, plus 1 subtask & 1 cancelled)
    const pA = await (
      await page.request.post("/api/v1/projects", {
        headers: { "x-csrf-token": csrf, origin },
        data: { name: "Empty Project A" },
      })
    ).json();
    const pAUid = pA.project.project_uid as string;

    const pB = await (
      await page.request.post("/api/v1/projects", {
        headers: { "x-csrf-token": csrf, origin },
        data: { name: "Active Project B" },
      })
    ).json();
    const pBUid = pB.project.project_uid as string;

    const makeTask = async (title: string, parent?: string) => {
      const r = await page.request.post(`/api/v1/projects/${pBUid}/tasks`, {
        headers: { "x-csrf-token": csrf, origin },
        data: { title, parent_task_uid: parent ?? null },
      });
      return (await r.json()).task_uid as string;
    };
    const t1 = await makeTask("B1");
    const t2 = await makeTask("B2");
    const t3 = await makeTask("B3");
    const t4 = await makeTask("B4 Cancelled");
    await makeTask("B3 Sub", t3);

    for (const tid of [t1, t2]) {
      await page.request.post(`/api/v1/projects/${pBUid}/tasks/${tid}/status`, {
        headers: { "x-csrf-token": csrf, origin },
        data: { status: "done" },
      });
    }
    await page.request.post(`/api/v1/projects/${pBUid}/tasks/${t4}/cancel`, {
      headers: { "x-csrf-token": csrf, origin },
      data: {},
    });

    // 1. Check /projects cards backfill: Project A shows "暂无任务", Project B shows open=1 & 66.7%
    await page.reload({ waitUntil: "networkidle" });
    await expect(page.getByTestId(`card-progress-${pAUid}`)).toContainText("暂无任务");
    await expect(page.getByTestId(`card-progress-${pBUid}`)).toContainText("66.7%");
    await expect(page.getByTestId(`card-progress-${pBUid}`)).toContainText("1");

    // 2. Navigate to Global /progress -> weighted completion is 66.7% (2/3), subtasks 0/1
    await page.goto("/progress");
    await expect(page.getByTestId("progress-view")).toBeVisible({ timeout: 10000 });
    await expect(page.getByTestId("metric-completion")).toContainText("66.7%");
    await expect(page.getByTestId("metric-subtasks")).toContainText("0/1");
    await runAxe(page);

    // 3. Navigate to Project B /progress -> edit health=at_risk & manual progress=70%
    await page.goto(`/projects/${pBUid}/progress`);
    await expect(page.getByTestId("progress-meta-form")).toBeVisible({ timeout: 10000 });
    await page.getByTestId("meta-health-select").selectOption("at_risk");
    await page.getByTestId("meta-manual-pct").fill("70");
    await page.getByTestId("meta-manual-note").fill("On track with vendor");
    await page.getByTestId("meta-save-btn").click();
    await expect(page.getByTestId(`manual-pct-${pBUid}`)).toContainText("70%");

    // Switch to English and check axe-core 0 violations
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await runAxe(page);

    await ctx.close();
  });
});

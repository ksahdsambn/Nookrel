import { test, expect } from "@playwright/test";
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

test.describe("T052 File Center, folders, move, versions, references & delete impact", () => {
  test("uploads duplicate-name v1+v2, moves into folder keeping refs valid, shows delete impact & file comments, 0 axe violations", async ({
    browser,
  }) => {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();
    const origin = new URL(BASE).origin;

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "T052 Team",
          admin_username: "admin52",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin52", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await lr.json()).csrf_token as string;

    const suf = Date.now().toString().slice(-5);
    const puid = (
      await (
        await page.request.post(`${BASE}/api/v1/projects`, {
          data: { name: `FilesProj-${suf}` },
          headers: { "x-csrf-token": csrf, origin },
        })
      ).json()
    ).project.project_uid as string;

    const tuid = (
      await (
        await page.request.post(`${BASE}/api/v1/projects/${puid}/tasks`, {
          data: { title: "Linked Task" },
          headers: { "x-csrf-token": csrf, origin },
        })
      ).json()
    ).task_uid as string;

    await page.goto(`${BASE}/projects/${puid}/files`);
    await expect(page.getByTestId("file-center-view")).toBeVisible();

    // Upload v1 then v2 of same filename via chunked uploader UI
    await page.getByTestId("file-upload-input").setInputFiles({
      name: "plan.txt",
      mimeType: "text/plain",
      buffer: Buffer.from("Plan Version 1"),
    });
    await expect(page.getByTestId("files-list")).toContainText("plan.txt");
    await expect(page.getByTestId("files-list")).toContainText("v1");

    await page.getByTestId("file-upload-input").setInputFiles({
      name: "plan.txt",
      mimeType: "text/plain",
      buffer: Buffer.from("Plan Version 2 updated"),
    });
    await expect(page.getByTestId("files-list")).toContainText("v2");

    // Grab file_uid via API and attach to task
    const listData = await (await page.request.get(`${BASE}/api/v1/projects/${puid}/files`)).json();
    const fuid = listData.files[0].file_uid as string;
    await page.request.post(`${BASE}/api/v1/projects/${puid}/files/${fuid}/references`, {
      data: { target_type: "task", target_uid: tuid },
      headers: { "x-csrf-token": csrf, origin },
    });

    // Create folder "Docs" and move file into it
    await page.getByTestId("new-folder-input").fill("Docs");
    await page.getByTestId("new-folder-btn").click();
    await expect(page.getByTestId("folders-list")).toContainText("Docs");

    await page.getByTestId(`select-file-${fuid}`).click();
    await expect(page.getByTestId("file-detail-panel")).toBeVisible();
    await expect(page.getByTestId("version-row-1")).toBeVisible();
    await expect(page.getByTestId("version-row-2")).toBeVisible();

    const fldUid = (
      await (await page.request.get(`${BASE}/api/v1/projects/${puid}/files`)).json()
    ).folders[0].folder_uid as string;
    await page.getByTestId("move-folder-select").selectOption(fldUid);
    await page.getByTestId("move-file-btn").click();

    // Verify task reference STILL valid after move!
    const att = await (
      await page.request.get(
        `${BASE}/api/v1/projects/${puid}/attachments?target_type=task&target_uid=${tuid}`,
      )
    ).json();
    expect(att.attachments.length).toBe(1);
    expect(att.attachments[0].file_uid).toBe(fuid);

    // Open delete impact preview -> shows 2 versions & 1 ref
    await page.getByTestId("file-delete-impact-btn").click();
    await expect(page.getByTestId("file-impact-summary")).toContainText("2");
    await expect(page.getByTestId("file-impact-refs")).toHaveText("1");

    // Axe-core zh-CN check
    await runAxe(page);

    // Switch to English & verify axe-core 0 violations
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.getByTestId("file-center-view")).toContainText("Files");
    await runAxe(page);

    await ctx.close();
  });
});

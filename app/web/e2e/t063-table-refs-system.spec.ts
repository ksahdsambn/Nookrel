import { expect, test } from "./support/v030";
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

async function addField(
  page: import("@playwright/test").Page,
  name: string,
  fieldType: string,
  opts?: { autoPrefix?: string },
): Promise<string> {
  const list = page.getByTestId("field-list").locator("li");
  const prevCount = await list.count();
  await page.getByTestId("new-field-name-input").fill(name);
  await page.getByTestId("new-field-type-select").selectOption(fieldType);
  if (opts?.autoPrefix !== undefined) {
    await page.getByTestId("field-cfg-auto-prefix").fill(opts.autoPrefix);
  }
  await page.getByTestId("add-field-btn").click();
  await expect(list).toHaveCount(prevCount + 1);
  const tid = await list.nth(prevCount).getAttribute("data-testid");
  return tid!.replace("field-row-", "");
}

test.describe("T063 Structured data table references, auto-number & system audit fields", () => {
  test("creates reference & system fields, increments auto-number, redacts deleted task reference with zero title leak, 0 axe violations", async ({
    page,
  }) => {
    const origin = new URL(BASE).origin;
    const secretTaskTitle = "机密合同任务-SECRET-T063";
    const docTitle = "规范文档-T063";

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T063 Team",
          admin_username: "admin63",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin63", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lr.status()).toBe(200);
    const csrf = (await lr.json()).csrf_token as string;

    const projResp = await page.request.post(`${BASE}/api/v1/projects`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { name: "T063 引用与系统字段项目", description: "T063 E2E" },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    // Create referenced task with secret title
    const taskResp = await page.request.post(`${BASE}/api/v1/projects/${puid}/tasks`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { title: secretTaskTitle },
    });
    expect(taskResp.status()).toBe(201);
    const taskBody = await taskResp.json();
    const taskUid = (taskBody.task_uid ?? taskBody.task?.task_uid) as string;
    expect(taskUid).toBeTruthy();

    // Create referenced document
    const docResp = await page.request.post(`${BASE}/api/v1/projects/${puid}/docs`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { title: docTitle, blocks: [] },
    });
    expect(docResp.status()).toBe(201);
    const docBody = await docResp.json();
    const docUid = (docBody.document?.doc_uid ?? docBody.doc_uid) as string;
    expect(docUid).toBeTruthy();

    await page.goto(`${BASE}/projects/${puid}/tables`);
    await expect(page.getByTestId("tables-workspace")).toBeVisible();

    // Create table (starts with primary text field)
    await page.getByTestId("new-table-name-input").fill("项目资产台账");
    await page.getByTestId("create-table-btn").click();
    await expect(page.getByTestId("active-table-name")).toHaveText("项目资产台账");

    const firstRowTid = await page
      .getByTestId("field-list")
      .locator("li")
      .nth(0)
      .getAttribute("data-testid");
    const fTitle = firstRowTid!.replace("field-row-", "");

    // Add T063 fields: task, document, auto_number, created_by, updated_at
    const fTask = await addField(page, "关联任务", "task");
    const fDoc = await addField(page, "关联文档", "document");
    const fAuto = await addField(page, "自动编号", "auto_number");
    const fCreatedBy = await addField(page, "创建人", "created_by");
    const fUpdatedAt = await addField(page, "修改时间", "updated_at");

    // Switch to classic view to exercise full multi-field record editor form
    await page.getByTestId("records-view-classic-btn").click();

    // Record 1: verify system fields are disabled & readonly, select task and document
    await page.getByTestId("new-record-btn").click();
    await expect(page.getByTestId("record-editor-form")).toBeVisible();
    await expect(page.getByTestId(`record-readonly-${fAuto}`)).toBeDisabled();
    await expect(page.getByTestId(`record-readonly-${fCreatedBy}`)).toBeDisabled();
    await expect(page.getByTestId(`record-readonly-${fUpdatedAt}`)).toBeDisabled();

    // Verify 0 axe violations with record editor (including readonly & reference selects) open
    await runAxe(page);

    await page.getByTestId(`record-input-${fTitle}`).fill("合同审批单 A");
    await page.getByTestId(`record-input-${fTask}`).selectOption(taskUid);
    await page.getByTestId(`record-input-${fDoc}`).selectOption(docUid);
    await page.getByTestId("save-record-btn").click();
    await expect(page.getByTestId("tables-error")).toHaveCount(0);

    // Record 2
    await page.getByTestId("new-record-btn").click();
    await expect(page.getByTestId("record-editor-form")).toBeVisible();
    await expect(page.getByTestId(`record-readonly-${fAuto}`)).toBeDisabled();
    await page.getByTestId(`record-input-${fTitle}`).fill("合同审批单 B");
    await page.getByTestId(`record-input-${fTask}`).selectOption(taskUid);
    await page.getByTestId(`record-input-${fDoc}`).selectOption(docUid);
    await page.getByTestId("save-record-btn").click();
    await expect(page.getByTestId("tables-error")).toHaveCount(0);

    // Verify auto-number increments (1, 2) and system audit fields populated
    const rows = page.getByTestId("basic-records-table").locator("tbody tr");
    await expect(rows).toHaveCount(2);
    const rec1Uid = (await rows.nth(0).getAttribute("data-testid"))!.replace("record-row-", "");
    const rec2Uid = (await rows.nth(1).getAttribute("data-testid"))!.replace("record-row-", "");

    await expect(page.getByTestId(`cell-${rec1Uid}-${fAuto}`)).toHaveText("1");
    await expect(page.getByTestId(`cell-${rec2Uid}-${fAuto}`)).toHaveText("2");
    await expect(page.getByTestId(`cell-${rec1Uid}-${fTask}`)).toHaveText(secretTaskTitle);
    await expect(page.getByTestId(`cell-${rec1Uid}-${fDoc}`)).toHaveText(docTitle);
    await expect(page.getByTestId(`cell-${rec1Uid}-${fCreatedBy}`)).toHaveText(/\S+/);
    await expect(page.getByTestId(`cell-${rec2Uid}-${fCreatedBy}`)).toHaveText(/\S+/);
    await expect(page.getByTestId(`cell-${rec1Uid}-${fUpdatedAt}`)).toHaveText(/\d{4}-\d{2}-\d{2}T/);
    await expect(page.getByTestId(`cell-${rec2Uid}-${fUpdatedAt}`)).toHaveText(/\d{4}-\d{2}-\d{2}T/);

    // Delete the referenced task via API
    const delTaskResp = await page.request.post(
      `${BASE}/api/v1/projects/${puid}/tasks/${taskUid}/delete`,
      {
        headers: { "x-csrf-token": csrf, origin },
      },
    );
    expect(delTaskResp.status()).toBe(200);

    // Reload the tables page and assert stale badge shown + zero secret task title leak
    await page.reload();
    await expect(page.getByTestId("basic-records-table")).toBeVisible();

    const staleBadge1 = page.getByTestId(`stale-ref-badge-${rec1Uid}-${fTask}`);
    const staleBadge2 = page.getByTestId(`stale-ref-badge-${rec2Uid}-${fTask}`);
    await expect(staleBadge1).toBeVisible();
    await expect(staleBadge2).toBeVisible();
    await expect(staleBadge1).toContainText(taskUid);
    await expect(staleBadge2).toContainText(taskUid);

    // Document reference remains intact
    await expect(page.getByTestId(`cell-${rec1Uid}-${fDoc}`)).toHaveText(docTitle);

    // Zero leak of deleted task's secret title in visible text and DOM markup
    const bodyText = await page.locator("body").innerText();
    expect(bodyText).not.toContain(secretTaskTitle);
    const htmlContent = await page.content();
    expect(htmlContent).not.toContain(secretTaskTitle);

    // Final axe-core accessibility check
    await runAxe(page);
  });
});

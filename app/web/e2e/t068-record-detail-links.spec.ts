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
  const severe = results.violations.filter(
    (v: { impact?: string }) => v.impact === "critical" || v.impact === "serious",
  );
  expect(severe, JSON.stringify(severe)).toEqual([]);
  expect(results.violations, JSON.stringify(results.violations)).toEqual([]);
}

async function seedProjectFile(
  page: import("@playwright/test").Page,
  origin: string,
  csrf: string,
  puid: string,
  fileName: string,
  content: string,
): Promise<string> {
  const buf = Buffer.from(content, "utf8");
  const initRes = await page.request.post(`${BASE}/api/v1/projects/${puid}/uploads`, {
    headers: { origin, "x-csrf-token": csrf },
    data: {
      file_name: fileName,
      declared_mime: "text/plain",
      folder_uid: null,
      total_size_bytes: buf.length,
      chunk_size_bytes: 256 * 1024,
    },
  });
  expect(initRes.status()).toBeLessThan(300);
  const { session_uid } = (await initRes.json()) as { session_uid: string };

  const chunkRes = await page.request.put(
    `${BASE}/api/v1/projects/${puid}/uploads/${session_uid}/chunks/0`,
    {
      headers: {
        origin,
        "x-csrf-token": csrf,
        "content-type": "application/octet-stream",
      },
      data: buf,
    },
  );
  expect(chunkRes.status()).toBeLessThan(300);

  const compRes = await page.request.post(
    `${BASE}/api/v1/projects/${puid}/uploads/${session_uid}/complete`,
    {
      headers: { origin, "x-csrf-token": csrf },
      data: {},
    },
  );
  expect(compRes.status()).toBeLessThan(300);

  const listRes = await page.request.get(`${BASE}/api/v1/projects/${puid}/files`);
  expect(listRes.status()).toBe(200);
  const files = ((await listRes.json()) as { files: Array<{ file_uid: string; name: string }> })
    .files;
  const match = files.find((f) => f.name === fileName) ?? files[0];
  expect(match).toBeTruthy();
  return match!.file_uid;
}

test.describe("T068 Record Detail Drawer, Attachments, Comments, History, Deep Link & Task Linkage", () => {
  test("verifies drawer detail edits/comments/attachments/history, bidirectional task links, deep-link revocation without leak, bilingual UI & 0 axe violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);

    const ctxAdmin = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const ctxMember = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const pageAdmin = await ctxAdmin.newPage();
    const pageMember = await ctxMember.newPage();

    // 1. Seed admin, member B, project, table, record R, task T, and project file F
    const st0 = await (await pageAdmin.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await pageAdmin.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T068 Team",
          admin_username: "admin68",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lrAdm = await pageAdmin.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin68", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lrAdm.status()).toBe(200);
    const csrfAdm = (await lrAdm.json()).csrf_token as string;

    const memberUsername = `member68_${suf}`;
    const uResp = await pageAdmin.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        username: memberUsername,
        password: "MemberPassword123!",
        display_name: "Member 68",
      },
    });
    expect(uResp.status()).toBe(201);
    const memberUid = (await uResp.json()).user_uid as string;

    const projResp = await pageAdmin.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { name: `T068 记录详情与任务关联-${suf}` },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    const memResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/members`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { subject_uid: memberUid, role: "viewer" },
    });
    expect(memResp.status()).toBe(200);

    const tblResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        name: "客户需求台账",
        fields: [
          { name: "标题", field_type: "text", is_primary: true },
          { name: "备注", field_type: "text" },
        ],
      },
    });
    expect(tblResp.status()).toBe(201);
    const tblJson = await tblResp.json();
    const tuid = tblJson.table.table_uid as string;
    const fPrimary = tblJson.table.fields[0].field_uid as string;
    const fNotes = tblJson.table.fields[1].field_uid as string;

    const INITIAL_TITLE = `机密客户合同-${suf}`;
    const UPDATED_TITLE = `已更新合同记录-${suf}`;
    const COMMENT_TEXT = `请核对付款节点-${suf}`;

    const recResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          values: {
            [fPrimary]: INITIAL_TITLE,
            [fNotes]: "初始备注",
          },
        },
      },
    );
    expect(recResp.status()).toBe(201);
    const ruid = (await recResp.json()).record.record_uid as string;

    const taskResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/tasks`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { title: `跟进客户签约-${suf}` },
    });
    expect(taskResp.status()).toBeLessThan(300);
    const taskUid = (await taskResp.json()).task_uid as string;

    const fileUid = await seedProjectFile(
      pageAdmin,
      origin,
      csrfAdm,
      puid,
      `contract-${suf}.txt`,
      "Signed agreement content for T068",
    );

    const deepLinkPath = `/projects/${puid}/tables/${tuid}/records/${ruid}`;

    // 2. Open table -> open Record Detail Drawer -> attach file, link task, post comment
    await pageAdmin.goto(`${BASE}/projects/${puid}/tables`);
    await expect(pageAdmin.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(pageAdmin.getByTestId(`grid-row-detail-${ruid}`)).toBeVisible();

    await pageAdmin.getByTestId(`grid-row-detail-${ruid}`).click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(pageAdmin.getByTestId("record-deep-link-path")).toContainText(deepLinkPath);

    // Attach project file F
    await pageAdmin.getByTestId("record-attach-file-input").fill(fileUid);
    await pageAdmin.getByTestId("record-attach-file-btn").click();
    await expect(pageAdmin.getByTestId(`record-attachment-${fileUid}`)).toBeVisible();
    await expect(pageAdmin.getByTestId("record-attachments-list")).toContainText(
      `contract-${suf}.txt`,
    );

    // Link task T
    await pageAdmin.getByTestId("record-tab-links").click();
    await pageAdmin.getByTestId("record-link-task-input").fill(taskUid);
    await pageAdmin.getByTestId("record-link-task-btn").click();
    await expect(pageAdmin.getByTestId(`linked-task-${taskUid}`)).toBeVisible();

    // Post comment
    await pageAdmin.getByTestId("record-tab-comments").click();
    await pageAdmin.getByTestId("record-comment-input").fill(COMMENT_TEXT);
    await pageAdmin.getByTestId("record-comment-submit").click();
    await expect(pageAdmin.getByTestId("record-comments-list")).toContainText(COMMENT_TEXT);

    // Axe-core check on Record Detail Drawer (zh-CN)
    await pageAdmin.getByTestId("record-tab-fields").click();
    await runAxe(pageAdmin);

    // 3. Navigate to Tasks tab -> open Task T -> verify linked record R -> click to open deep link
    await pageAdmin.goto(`${BASE}/projects/${puid}/tasks`);
    await expect(pageAdmin.getByTestId("tasks-list")).toBeVisible();
    await pageAdmin.getByTestId(`open-task-${taskUid}`).click();
    await expect(pageAdmin.getByTestId("task-detail-panel")).toBeVisible();
    await expect(pageAdmin.getByTestId("task-linked-records")).toBeVisible();
    await expect(pageAdmin.getByTestId(`task-linked-record-${ruid}`)).toContainText(INITIAL_TITLE);

    // Axe-core check on Task detail + linked records (zh-CN)
    await runAxe(pageAdmin);

    // Click linked record R -> deep link opens Record Detail Drawer with Return to Task button
    await pageAdmin.getByTestId(`task-linked-record-${ruid}`).click();
    await expect(pageAdmin).toHaveURL(new RegExp(`/projects/${puid}/tables/${tuid}/records/${ruid}$`));
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(pageAdmin.getByTestId("record-drawer-return-btn")).toBeVisible();
    await expect(pageAdmin.getByTestId(`record-detail-field-${fPrimary}`)).toHaveValue(INITIAL_TITLE);

    // 4. Edit field on Record R inside drawer -> save -> verify version & history sync -> verify Grid & Task sync
    await pageAdmin.getByTestId(`record-detail-field-${fPrimary}`).fill(UPDATED_TITLE);
    await pageAdmin.getByTestId(`record-detail-field-${fNotes}`).fill("已核对完成");
    await pageAdmin.getByTestId("record-detail-save").click();
    await expect(pageAdmin.getByTestId("record-detail-notice")).toBeVisible();
    await expect(pageAdmin.getByTestId("record-detail-version")).toContainText("v2");

    // Verify history timeline updates synchronously
    await pageAdmin.getByTestId("record-tab-history").click();
    await expect(pageAdmin.getByTestId("record-history-list")).toBeVisible();
    await expect(pageAdmin.getByTestId("record-history-item-2")).toBeVisible();

    // Return back to origin Task T and confirm synced primary value
    await pageAdmin.getByTestId("record-drawer-return-btn").click();
    await expect(pageAdmin.getByTestId("task-detail-panel")).toBeVisible();
    await expect(pageAdmin.getByTestId(`task-linked-record-${ruid}`)).toContainText(UPDATED_TITLE);

    // Re-open Record R from Task T, then close drawer to verify Grid view reflects updated value immediately
    await pageAdmin.getByTestId(`task-linked-record-${ruid}`).click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeVisible();
    await pageAdmin.getByTestId("record-detail-close").click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeHidden();
    await expect(pageAdmin.getByTestId(`grid-cell-${ruid}-${fPrimary}`)).toContainText(
      UPDATED_TITLE,
    );

    // 5. Bilingual switch (zh-CN -> en) & axe-core on Record Detail Drawer and Task Linked Records
    await pageAdmin.getByTestId("tool-avatar").click();
    await pageAdmin.getByRole("button", { name: "English" }).click();
    await expect(pageAdmin.locator("html")).toHaveAttribute("lang", "en");

    await pageAdmin.getByTestId(`grid-cell-${ruid}-${fPrimary}`).click();
    await pageAdmin.getByTestId("grid-open-detail-btn").click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toContainText("Record Details");
    await runAxe(pageAdmin);

    await pageAdmin.getByTestId("record-tab-links").click();
    await pageAdmin.getByTestId(`linked-task-${taskUid}`).click();
    await expect(pageAdmin.getByTestId("task-linked-records")).toContainText("Linked Table Records");
    await expect(pageAdmin.getByTestId(`task-linked-record-${ruid}`)).toContainText(UPDATED_TITLE);
    await runAxe(pageAdmin);

    // 6. Dual-context revocation test: Member B authorized -> sees Record R; revoked -> 404 denied banner with ZERO title leak
    const lrMem = await pageMember.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: memberUsername, password: "MemberPassword123!" },
      headers: { origin },
    });
    expect(lrMem.status()).toBe(200);

    await pageMember.goto(`${BASE}${deepLinkPath}`);
    await expect(pageMember.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(pageMember.getByTestId(`record-detail-field-${fPrimary}`)).toHaveValue(
      UPDATED_TITLE,
    );

    // Admin revokes Member B's project membership
    const rmResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/members/remove`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { subject_uid: memberUid },
    });
    expect(rmResp.status()).toBe(200);

    // Direct API check as revoked Member B -> 404 with zero record title leak
    const revokedApiResp = await pageMember.request.get(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records/${ruid}`,
    );
    expect(revokedApiResp.status()).toBe(404);
    const revokedApiBody = await revokedApiResp.text();
    expect(revokedApiBody).not.toContain(UPDATED_TITLE);
    expect(revokedApiBody).not.toContain(INITIAL_TITLE);

    // Reload deep link in Member B browser -> sees record-deep-link-denied and ZERO leaked title in DOM/HTML
    await pageMember.reload();
    await expect(pageMember.getByTestId("record-deep-link-denied")).toBeVisible();
    const memberText = await pageMember.locator("body").innerText();
    const memberHtml = await pageMember.content();
    expect(memberText).not.toContain(UPDATED_TITLE);
    expect(memberHtml).not.toContain(UPDATED_TITLE);
    expect(memberText).not.toContain(INITIAL_TITLE);
    expect(memberHtml).not.toContain(INITIAL_TITLE);

    await ctxMember.close();
    await ctxAdmin.close();
  });
});

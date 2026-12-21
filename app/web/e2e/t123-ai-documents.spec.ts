import { expect, test } from "@playwright/test";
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

interface TableFieldResp {
  field_uid: string;
  name: string;
  field_type: string;
}

interface TableRecordResp {
  record_uid: string;
  version: number;
  values: Record<string, unknown>;
}

interface DocBlockResp {
  block_uid: string;
  block_type: string;
  content: unknown;
}

function extractBlockText(b: DocBlockResp): string {
  const raw = b.content;
  if (Array.isArray(raw)) {
    return raw
      .map((node) =>
        node && typeof node === "object" && "text" in node
          ? String((node as { text?: unknown }).text ?? "")
          : typeof node === "string"
            ? node
            : "",
      )
      .join("");
  }
  if (raw && typeof raw === "object" && "text" in raw) {
    return String((raw as { text?: unknown }).text ?? "");
  }
  return String(raw ?? "");
}

test.describe("T123 AI Document Selection Edit, Report Generation, Source Freshness, Publish Preview & Bilingual a11y", () => {
  test("verifies block-scoped selection edit preserving untouched blocks, table-backed report generation + data check + source-updated warning + refresh, session-to-doc cancel zero team docs, bilingual & axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const page = await ctx.newPage();

    try {
      // 1. Bootstrap & login admin in zh-CN
      const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        await page.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T123 Team",
            admin_username: "admin",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
      }

      let loggedIn = false;
      for (const candidate of ["admin", "admin123", "admin122", "admin121", "admin120"]) {
        const res = await page.request.post(`${BASE}/api/v1/auth/login`, {
          data: { identifier: candidate, password: "AdminPassword123!" },
          headers: { origin },
        });
        if (res.status() === 200) {
          loggedIn = true;
          break;
        }
      }
      expect(loggedIn).toBe(true);

      const adminStatus = (await (await page.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
      };
      const headers = { origin, "X-CSRF-Token": String(adminStatus.csrf_token ?? "") };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers,
      });

      const suf = Date.now().toString().slice(-5);

      // 2. Create project, linked asset table ($30 + $40 = $70), and multi-block doc
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: {
          name: `T123DocAiProj-${suf}`,
          description: "T123 AI document editing & report freshness",
          timezone: "Asia/Shanghai",
        },
        headers,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = (
        (await projRes.json()) as { project: { project_uid: string } }
      ).project.project_uid;

      const tableRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tables`, {
        data: {
          name: "月度费用明细表",
          description: "T123 linked report table",
          fields: [
            { name: "项目名称", field_type: "text", is_primary: true },
            { name: "月费", field_type: "decimal", config: { scale: 2, rounding: "half_up" } },
          ],
        },
        headers,
      });
      expect(tableRes.status(), await tableRes.text()).toBe(201);
      const tableJson = (await tableRes.json()) as {
        table: { table_uid: string; fields: TableFieldResp[] };
      };
      const tableUid = tableJson.table.table_uid;
      const nameFieldUid = tableJson.table.fields.find((f) => f.name === "项目名称")!.field_uid;
      const amountFieldUid = tableJson.table.fields.find((f) => f.name === "月费")!.field_uid;

      const rec1Res = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records`,
        { data: { values: { [nameFieldUid]: "服务器A", [amountFieldUid]: "30" } }, headers },
      );
      expect(rec1Res.status()).toBe(201);
      const rec2Res = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records`,
        { data: { values: { [nameFieldUid]: "服务器B", [amountFieldUid]: "40" } }, headers },
      );
      expect(rec2Res.status()).toBe(201);
      const rec2 = ((await rec2Res.json()) as { record: TableRecordResp }).record;

      const blk1Uid = `blk-edit-${suf}`;
      const blk2Uid = `blk-keep-${suf}`;
      const untouchedText = `未选区块-原样保留-${suf}`;
      const docRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/docs`, {
        data: {
          title: `选区改写测试文档-${suf}`,
          blocks: [
            {
              block_uid: blk1Uid,
              block_type: "paragraph",
              content: [{ type: "text", text: "这是需要改写的原始第一段内容。" }],
            },
            {
              block_uid: blk2Uid,
              block_type: "paragraph",
              content: [{ type: "text", text: untouchedText }],
            },
          ],
        },
        headers,
      });
      expect(docRes.status(), await docRes.text()).toBe(201);
      const docUid = ((await docRes.json()) as { document: { doc_uid: string } }).document.doc_uid;

      // 3. Selection Rewrite: select ONLY blk1 -> preview -> submit -> approve -> execute
      await page.goto(`${BASE}/projects/${projectUid}/docs`);
      await expect(page.getByTestId(`open-doc-${docUid}`)).toBeVisible({ timeout: 15000 });
      await page.getByTestId(`open-doc-${docUid}`).click();
      await expect(page.getByTestId("doc-ai-tools-btn")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("doc-ai-tools-btn").click();
      await expect(page.getByTestId("ai-doc-tools-panel")).toBeVisible({ timeout: 10000 });

      await page.getByTestId(`ai-doc-select-block-${blk1Uid}`).check();
      await page.getByTestId("ai-doc-op-select").selectOption("rewrite");
      await page.getByTestId("ai-doc-instruction").fill("请精炼表达并突出重点");
      await runAxe(page);

      const selPrevP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/docs/${docUid}/selection-edit/preview`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("ai-doc-selection-preview-btn").click();
      expect([200, 201]).toContain((await selPrevP).status());

      await expect(page.getByTestId("ai-change-plan-drawer")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("plan-submit-btn").click();
      await expect(page.getByTestId("plan-approve-btn")).toBeVisible({ timeout: 10000 });
      await page.getByTestId("plan-approve-btn").click();
      await expect(page.getByTestId("plan-execute-btn")).toBeVisible({ timeout: 10000 });

      const execSelP = page.waitForResponse(
        (r) => r.url().endsWith("/ai/runs") && r.request().method() === "POST",
      );
      await page.getByTestId("plan-execute-btn").click();
      expect([200, 201]).toContain((await execSelP).status());
      await expect(page.getByTestId("ai-run-status-drawer")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("run-status-pill")).toHaveAttribute(
        "data-run-status",
        "succeeded",
      );

      // Verify ONLY blk1 changed while blk2 remained verbatim!
      const docAfter = (
        (await (await page.request.get(`${BASE}/api/v1/docs/${docUid}`)).json()) as {
          document: { blocks: DocBlockResp[] };
        }
      ).document;
      const b1After = docAfter.blocks.find((b) => b.block_uid === blk1Uid)!;
      const b2After = docAfter.blocks.find((b) => b.block_uid === blk2Uid)!;
      expect(extractBlockText(b1After)).not.toBe("这是需要改写的原始第一段内容。");
      expect(extractBlockText(b2After)).toBe(untouchedText);

      // 4. Generate Table-Backed Report -> approve -> execute -> verify data check -> mutate table ($40->$45) -> "来源已更新" -> refresh
      const reportTitle = `月度费用报告-${suf}`;
      await page.goto(`${BASE}/projects/${projectUid}/docs`);
      await expect(page.getByTestId("doc-ai-generate-open-btn")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("doc-ai-generate-open-btn").click();
      await expect(page.getByTestId("ai-doc-generate-form")).toBeVisible({ timeout: 10000 });

      await page.getByTestId("ai-doc-gen-title").fill(reportTitle);
      await page.getByTestId("ai-doc-gen-criteria").fill("按月费资产表实时汇总");
      await page.getByTestId("ai-doc-gen-table").fill(tableUid);
      await page.getByTestId("ai-doc-gen-amount-field").fill(amountFieldUid);
      await page.getByTestId("ai-doc-gen-prompt").fill("生成月度费用汇总报告并标注待确认推论");

      const genPrevP = page.waitForResponse(
        (r) => r.url().endsWith("/ai/docs/generate/preview") && r.request().method() === "POST",
      );
      await page.getByTestId("ai-doc-gen-submit-btn").click();
      expect([200, 201]).toContain((await genPrevP).status());

      await expect(page.getByTestId("ai-change-plan-drawer")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("plan-submit-btn").click();
      await expect(page.getByTestId("plan-approve-btn")).toBeVisible({ timeout: 10000 });
      await page.getByTestId("plan-approve-btn").click();
      await expect(page.getByTestId("plan-execute-btn")).toBeVisible({ timeout: 10000 });

      const execGenP = page.waitForResponse(
        (r) => r.url().endsWith("/ai/runs") && r.request().method() === "POST",
      );
      await page.getByTestId("plan-execute-btn").click();
      expect([200, 201]).toContain((await execGenP).status());
      await expect(page.getByTestId("run-status-pill")).toHaveAttribute(
        "data-run-status",
        "succeeded",
      );

      // Locate newly created report doc
      const docsList = (
        (await (await page.request.get(`${BASE}/api/v1/projects/${projectUid}/docs`)).json()) as {
          documents: Array<{ doc_uid: string; title: string }>;
        }
      ).documents;
      const reportDoc = docsList.find((d) => d.title === reportTitle);
      expect(reportDoc).toBeDefined();
      const reportDocUid = reportDoc!.doc_uid;

      // Mutate record 2 ($40 -> $45) so report source becomes stale!
      const patchRec2 = await page.request.patch(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records/${rec2.record_uid}`,
        {
          data: {
            values: { [nameFieldUid]: "服务器B", [amountFieldUid]: "45" },
            expected_version: rec2.version,
          },
          headers,
        },
      );
      expect(patchRec2.status(), await patchRec2.text()).toBe(200);

      // Open report doc -> verify "来源已更新" banner appears!
      await page.goto(`${BASE}/projects/${projectUid}/docs`);
      await expect(page.getByTestId(`open-doc-${reportDocUid}`)).toBeVisible({ timeout: 15000 });
      await page.getByTestId(`open-doc-${reportDocUid}`).click();
      const freshnessBanner = page.getByTestId("doc-source-updated-banner");
      await expect(freshnessBanner).toBeVisible({ timeout: 15000 });
      await expect(freshnessBanner).toContainText("来源已更新");

      // Run Data Check inside AI Doc Tools panel
      await page.getByTestId("doc-ai-tools-btn").click();
      const dataCheckP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/docs/${reportDocUid}/data-check`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("ai-doc-datacheck-btn").click();
      expect((await dataCheckP).status()).toBe(200);
      await expect(page.getByTestId("ai-doc-datacheck-result")).toBeVisible();
      await runAxe(page);

      // 5. Session-to-Doc publish preview canceled -> ZERO new team docs created
      const docsCountBeforeCancel = (
        (await (await page.request.get(`${BASE}/api/v1/projects/${projectUid}/docs`)).json()) as {
          documents: unknown[];
        }
      ).documents.length;

      const sessRes = await page.request.post(`${BASE}/api/v1/ai/sessions`, {
        data: { project_uid: projectUid, title: `私密讨论-${suf}` },
        headers,
      });
      expect([200, 201]).toContain(sessRes.status());
      const sessUid = (
        (await sessRes.json()) as { session: { session_uid: string } }
      ).session.session_uid;

      const sessToDocRes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/ai/sessions/${sessUid}/to-doc/preview`,
        {
          data: { title: `取消发布的草稿-${suf}` },
          headers,
        },
      );
      expect([200, 201]).toContain(sessToDocRes.status());
      // Without approving/executing (canceling publish), team doc count stays identical!
      const docsCountAfterCancel = (
        (await (await page.request.get(`${BASE}/api/v1/projects/${projectUid}/docs`)).json()) as {
          documents: unknown[];
        }
      ).documents.length;
      expect(docsCountAfterCancel).toBe(docsCountBeforeCancel);

      // 6. Switch zh-CN -> en, verify bilingual labels + narrow screen (390x844) + axe 0 violations
      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();

      await expect(freshnessBanner).toContainText("Source Updated");
      await expect(page.getByTestId("doc-refresh-report-btn")).toHaveText("Refresh Report Preview");
      await runAxe(page);

      await page.setViewportSize({ width: 390, height: 844 });
      await expect(freshnessBanner).toBeVisible();
      await runAxe(page);

      // Click Refresh Report Preview -> opens refreshed change plan in drawer
      const refreshP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/docs/${reportDocUid}/refresh-report/preview`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("doc-refresh-report-btn").click();
      expect([200, 201]).toContain((await refreshP).status());
      await expect(page.getByTestId("ai-change-plan-drawer")).toBeVisible({ timeout: 15000 });
    } finally {
      await ctx.close();
    }
  });
});

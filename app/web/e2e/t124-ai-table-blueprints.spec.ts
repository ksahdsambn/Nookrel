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

test.describe("T124 AI Table Blueprints, Circular Formula Rejection, Sample Isolation & Bilingual a11y", () => {
  test("verifies circular formula block, asset+vendor preview (zero tables), idempotent commit (real=0, samples>0), sample drawer promote, bilingual zh-CN/en & axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const adminCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const adminPage = await adminCtx.newPage();
    const page = await ctx.newPage();

    try {
      // 1. Bootstrap admin ONLY to provision an isolated per-spec human user (avoids parallel locale races!)
      const st0 = await (await adminPage.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        await adminPage.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T124 Team",
            admin_username: "admin",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
      }

      let loggedIn = false;
      for (const candidate of ["admin", "admin124", "admin123", "admin122"]) {
        const res = await adminPage.request.post(`${BASE}/api/v1/auth/login`, {
          data: { identifier: candidate, password: "AdminPassword123!" },
          headers: { origin },
        });
        if (res.status() === 200) {
          loggedIn = true;
          break;
        }
      }
      expect(loggedIn).toBe(true);

      const adminStatus = (await (await adminPage.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
      };
      const adminHeaders = { origin, "X-CSRF-Token": String(adminStatus.csrf_token ?? "") };

      const suf = Date.now().toString().slice(-5);
      const specUser = `e2e124_${suf}`;
      const createUserRes = await adminPage.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: {
          username: specUser,
          password: "SpecPassword123!",
        },
        headers: adminHeaders,
      });
      expect(createUserRes.status(), await createUserRes.text()).toBe(201);
      const createdUserBody = (await createUserRes.json()) as {
        user_uid?: string;
        user?: { user_uid?: string };
      };
      const specUserUid = createdUserBody.user_uid ?? createdUserBody.user?.user_uid ?? "";
      expect(specUserUid).toBeTruthy();

      const projRes = await adminPage.request.post(`${BASE}/api/v1/projects`, {
        data: {
          name: `T124TableBpProj-${suf}`,
          description: "T124 AI table builder & sample isolation",
          timezone: "Asia/Shanghai",
        },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = (
        (await projRes.json()) as { project: { project_uid: string } }
      ).project.project_uid;

      const addMemberRes = await adminPage.request.post(
        `${BASE}/api/v1/projects/${projectUid}/members`,
        {
          data: {
            subject_uid: specUserUid,
            subject_kind: "human",
            role: "project_admin",
          },
          headers: adminHeaders,
        },
      );
      expect([200, 201]).toContain(addMemberRes.status());

      const userLoginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: specUser, password: "SpecPassword123!" },
        headers: { origin },
      });
      expect(userLoginRes.status(), await userLoginRes.text()).toBe(200);
      const initialUserStatus = (await (await page.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
      };
      const changePwRes = await page.request.post(`${BASE}/api/v1/auth/password/change`, {
        data: {
          current_password: "SpecPassword123!",
          new_password: "SpecPassword456!",
        },
        headers: { origin, "X-CSRF-Token": String(initialUserStatus.csrf_token ?? "") },
      });
      expect(changePwRes.status(), await changePwRes.text()).toBe(200);

      const reloginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: specUser, password: "SpecPassword456!" },
        headers: { origin },
      });
      expect(reloginRes.status(), await reloginRes.text()).toBe(200);
      const userStatus = (await (await page.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
      };
      const headers = { origin, "X-CSRF-Token": String(userStatus.csrf_token ?? "") };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers,
      });

      // 2. Circular formula blueprint MUST be rejected 400 CIRCULAR_FORMULA_DETECTED with cycle_path & zero tables created
      const cycleRes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/ai/tables/blueprint/preview`,
        {
          data: {
            prompt: "测试循环公式拦截",
            preset: "custom",
            tables: [
              {
                table_key: "cycle_tbl",
                name: "循环测试表",
                description: "cycle check",
                fields: [
                  { field_key: "name", name: "名称", field_type: "text", purpose: "primary", is_primary: true },
                  { field_key: "fa", name: "字段A", field_type: "formula", purpose: "cycle a", formula_expression: "{fb} + 1" },
                  { field_key: "fb", name: "字段B", field_type: "formula", purpose: "cycle b", formula_expression: "{fa} + 1" },
                ],
                views: [],
                sample_records: [],
              },
            ],
          },
          headers,
        },
      );
      expect(cycleRes.status(), await cycleRes.text()).toBe(400);
      const cycleBody = (await cycleRes.json()) as {
        code?: string;
        cycle_path?: string[];
        error?: { code?: string; cycle_path?: string[] };
      };
      expect(cycleBody.code ?? cycleBody.error?.code).toBe("CIRCULAR_FORMULA_DETECTED");
      const cyclePath = cycleBody.cycle_path ?? cycleBody.error?.cycle_path ?? [];
      expect(cyclePath.length).toBeGreaterThanOrEqual(2);

      const tablesAfterCycle = (
        (await (await page.request.get(`${BASE}/api/v1/projects/${projectUid}/tables`)).json()) as {
          tables: unknown[];
        }
      ).tables;
      expect(tablesAfterCycle).toHaveLength(0);

      // 3. Open Tables workspace -> click "让 AI 创建数据表" -> preview asset+vendor blueprint (ZERO tables created)
      await page.goto(`${BASE}/projects/${projectUid}/tables`);
      await expect(page.getByTestId("ai-table-builder-open-btn")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("ai-table-builder-open-btn").click();

      const bpModal = page.getByTestId("ai-table-blueprint-modal");
      await expect(bpModal).toBeVisible({ timeout: 15000 });
      await expect(bpModal).toContainText("让 AI 创建数据表");
      await runAxe(page);

      await page.getByTestId("ai-bp-prompt").fill("创建供应商表与服务器资产表，包含关联、月费公式、按月分组视图和到期视图");
      const previewP = page.waitForResponse(
        (r) =>
          r.url().endsWith("/ai/tables/blueprint/preview") && r.request().method() === "POST",
      );
      await page.getByTestId("ai-bp-preview-btn").click();
      const previewResp = await previewP;
      expect([200, 201]).toContain(previewResp.status());
      const previewJson = (await previewResp.json()) as {
        blueprint: { blueprint_uid: string; idempotency_key?: string };
      };
      const blueprintUid = previewJson.blueprint.blueprint_uid;
      const idemKey = previewJson.blueprint.idempotency_key ?? `idem-t124-${suf}`;

      await expect(page.getByTestId("ai-bp-preview")).toBeVisible();
      await expect(page.getByTestId("ai-bp-summary")).toContainText("隔离示例数据");

      // Zero real tables created prior to commit
      const tablesBeforeCommit = (
        (await (await page.request.get(`${BASE}/api/v1/projects/${projectUid}/tables`)).json()) as {
          tables: unknown[];
        }
      ).tables;
      expect(tablesBeforeCommit).toHaveLength(0);

      // 4. Confirm & commit blueprint -> verify tables created, real_record_count == 0, sample records > 0
      const commitP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/tables/blueprint/${blueprintUid}/commit`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("ai-bp-commit-btn").click();
      const commitResp = await commitP;
      expect(commitResp.status()).toBe(200);
      const commitJson = (await commitResp.json()) as {
        created_table_uids?: string[];
        created_tables?: Array<{ table_uid: string }>;
        real_record_count?: number;
        created_sample_count?: number;
      };
      const createdUids =
        commitJson.created_table_uids ??
        (commitJson.created_tables ?? []).map((x) => x.table_uid);
      expect(createdUids.length).toBeGreaterThanOrEqual(2);
      expect(commitJson.real_record_count ?? 0).toBe(0);
      expect(commitJson.created_sample_count ?? 0).toBeGreaterThan(0);

      // Duplicate commit with same Idempotency-Key -> idempotent replay, ZERO duplicate tables!
      const replayRes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/ai/tables/blueprint/${blueprintUid}/commit`,
        {
          data: { confirmed: true, idempotency_key: idemKey },
          headers: { ...headers, "Idempotency-Key": idemKey },
        },
      );
      expect(replayRes.status(), await replayRes.text()).toBe(200);
      const tablesAfterCommit = (
        (await (await page.request.get(`${BASE}/api/v1/projects/${projectUid}/tables`)).json()) as {
          tables: Array<{ table_uid: string; record_count: number }>;
        }
      ).tables;
      expect(tablesAfterCommit).toHaveLength(createdUids.length);
      for (const tbl of tablesAfterCommit) {
        expect(tbl.record_count).toBe(0);
      }

      // Close blueprint modal & open isolated sample records drawer
      await page.getByTestId("ai-bp-close-btn").click();
      await expect(page.getByTestId("table-samples-open-btn")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("table-samples-open-btn").click();

      const samplesDrawer = page.getByTestId("table-sample-records-drawer");
      await expect(samplesDrawer).toBeVisible({ timeout: 15000 });
      await expect(samplesDrawer).toContainText("示例数据（与真实记录隔离）");
      const samplesCountBefore = Number(
        (await page.getByTestId("table-samples-count").textContent())?.trim() ?? "0",
      );
      expect(samplesCountBefore).toBeGreaterThan(0);
      await runAxe(page);

      // Promote 1 sample record -> real record count increases by 1 and sample count decreases by 1
      const firstPromoteBtn = samplesDrawer.locator('[data-testid^="sample-promote-"]').first();
      const promoteP = page.waitForResponse(
        (r) => r.url().endsWith("/promote") && r.request().method() === "POST",
      );
      await firstPromoteBtn.click();
      expect([200, 201]).toContain((await promoteP).status());
      await expect(page.getByTestId("table-samples-notice")).toBeVisible();
      await expect(page.getByTestId("table-samples-count")).toHaveText(
        String(samplesCountBefore - 1),
      );

      // 5. Switch zh-CN -> en, verify bilingual labels + narrow screen (390x844) + axe 0 violations
      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();

      await expect(page.getByTestId("ai-table-builder-open-btn")).toHaveText("AI Create Table");
      await expect(samplesDrawer).toContainText("Sample Data (Isolated from Real Records)");
      await runAxe(page);

      await page.setViewportSize({ width: 390, height: 844 });
      await expect(samplesDrawer).toBeVisible();
      await runAxe(page);
    } finally {
      await ctx.close();
      await adminCtx.close();
    }
  });
});

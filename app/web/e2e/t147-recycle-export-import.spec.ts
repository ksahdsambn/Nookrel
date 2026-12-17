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

interface ApiFieldDef {
  field_uid: string;
  name: string;
  field_type: string;
}

test.describe("T147 Full-Resource Recycle Bin & Verifiable Project Export/Import Package", () => {
  test("verifies archived project export (zero secrets/private AI), manifest verify, re-import with explicit permission confirmation, recycle bin restore, bilingual & 390x844 axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const page = await ctx.newPage();

    try {
      // 1. Bootstrap or login as root_admin and enforce zh-CN
      const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        const sr = await page.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T147 Team",
            admin_username: "admin147",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
        expect(sr.status(), await sr.text()).toBe(201);
      }

      let loggedIn = false;
      for (const candidate of [
        "admin147",
        "admin146",
        "admin145",
        "admin144",
        "admin143",
        "admin48",
        "admin",
      ]) {
        const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
          data: { identifier: candidate, password: "AdminPassword123!" },
          headers: { origin },
        });
        if (lr.status() === 200) {
          loggedIn = true;
          break;
        }
      }
      expect(loggedIn).toBe(true);

      const adminStatus = (await (
        await page.request.get(`${BASE}/api/v1/auth/status`)
      ).json()) as { csrf_token?: string };
      const adminHeaders = { origin, "X-CSRF-Token": String(adminStatus.csrf_token ?? "") };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers: adminHeaders,
      });

      // 2. Seed member alice, source project, task, doc, 2 tables + cross-table relation, file attachment, private AI session & Agent REST token
      const suf = Date.now().toString().slice(-6);
      const aliceUser = `alice147_${suf}`;
      const aliceRes = await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: { username: aliceUser, password: "AlicePassword123!" },
        headers: adminHeaders,
      });
      expect(aliceRes.status(), await aliceRes.text()).toBe(201);
      const aliceUid = ((await aliceRes.json()) as { user_uid: string }).user_uid;

      const projName = `T147ExportProj-${suf}`;
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: { name: projName, description: "Verifiable export/re-import source project" },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = ((await projRes.json()) as { project: { project_uid: string } }).project
        .project_uid;

      await page.request.post(`${BASE}/api/v1/projects/${projectUid}/members`, {
        data: { subject_kind: "human", subject_uid: aliceUid, role: "editor" },
        headers: adminHeaders,
      });

      // Task
      const taskRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tasks`, {
        data: { title: `Exportable Task ${suf}`, assignee_uid: aliceUid },
        headers: adminHeaders,
      });
      expect([200, 201]).toContain(taskRes.status());
      const srcTaskUid = ((await taskRes.json()) as { task_uid: string }).task_uid;

      // Document
      const docRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/docs`, {
        data: {
          title: `Exportable Doc ${suf}`,
          blocks: [
            {
              block_type: "paragraph",
              attrs: {},
              content: [{ type: "text", text: `Manifest body ${suf}` }],
            },
          ],
        },
        headers: adminHeaders,
      });
      expect([200, 201]).toContain(docRes.status());

      // Two structured tables + cross-table relation
      const tblARes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tables`, {
        data: {
          name: `Vendors-${suf}`,
          fields: [{ name: "VendorName", field_type: "text", is_primary: true }],
        },
        headers: adminHeaders,
      });
      expect(tblARes.status(), await tblARes.text()).toBe(201);
      const tblAJson = (await tblARes.json()) as {
        table: { table_uid: string; fields: ApiFieldDef[] };
      };
      const tblAUid = tblAJson.table.table_uid;
      const tblAPrimaryUid = tblAJson.table.fields[0]!.field_uid;

      const tblBRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tables`, {
        data: {
          name: `Deliverables-${suf}`,
          fields: [{ name: "ItemName", field_type: "text", is_primary: true }],
        },
        headers: adminHeaders,
      });
      expect(tblBRes.status(), await tblBRes.text()).toBe(201);
      const tblBJson = (await tblBRes.json()) as {
        table: { table_uid: string; fields: ApiFieldDef[] };
      };
      const tblBUid = tblBJson.table.table_uid;
      const tblBPrimaryUid = tblBJson.table.fields[0]!.field_uid;

      // Seed one record in each table
      await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tables/${tblAUid}/records`, {
        data: { values: { [tblAPrimaryUid]: `VendorOne-${suf}` } },
        headers: adminHeaders,
      });
      await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tables/${tblBUid}/records`, {
        data: { values: { [tblBPrimaryUid]: `ItemOne-${suf}` } },
        headers: adminHeaders,
      });

      // Create bidirectional cross-table relation via UI so schema lease is managed cleanly
      await page.goto(`${BASE}/projects/${projectUid}/tables`);
      await expect(page.getByTestId("tables-workspace")).toBeVisible({ timeout: 15000 });
      await page.getByTestId(`table-tab-${tblAUid}`).click();
      await page.getByTestId("table-add-relation-btn").click();
      await expect(page.getByTestId("relation-create-form")).toBeVisible();
      await page.getByTestId("relation-name-input").fill("Deliverables");
      await page.getByTestId("relation-target-table-select").selectOption(tblBUid);
      await page.getByTestId("relation-cardinality-select").selectOption("one_to_many");
      await page.getByTestId("relation-bidirectional-checkbox").check();
      await page.getByTestId("relation-reverse-name-input").fill("Vendor");
      await page.getByTestId("relation-create-submit-btn").click();
      await expect(page.getByTestId("relation-create-form")).toBeHidden({ timeout: 15000 });

      // Upload a file attachment via File Center UI and attach to task
      const fileContent = `Nookrel-T147-Original-File-Payload-${suf}`;
      await page.goto(`${BASE}/projects/${projectUid}/files`);
      await expect(page.getByTestId("file-center-view")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("file-upload-input").setInputFiles({
        name: `spec-${suf}.txt`,
        mimeType: "text/plain",
        buffer: Buffer.from(fileContent, "utf8"),
      });
      await expect(page.getByTestId("files-list")).toContainText(`spec-${suf}.txt`, {
        timeout: 15000,
      });
      const filesListRes = await page.request.get(`${BASE}/api/v1/projects/${projectUid}/files`);
      const filesListJson = (await filesListRes.json()) as {
        files: Array<{ file_uid: string }>;
      };
      const fileUid = filesListJson.files[0]!.file_uid;
      await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/files/${fileUid}/references`,
        {
          data: { target_type: "task", target_uid: srcTaskUid },
          headers: adminHeaders,
        },
      );

      // Seed sensitive objects that MUST be excluded from export: private AI session & Agent REST token
      const privateAiTitle = `TOP-SECRET-PRIVATE-AI-${suf}`;
      await page.request.post(`${BASE}/api/v1/ai/sessions`, {
        data: { project_uid: projectUid, title: privateAiTitle },
        headers: adminHeaders,
      });

      const agentRes = await page.request.post(`${BASE}/api/v1/agents/wizard`, {
        data: {
          display_name: `ExportGuardBot-${suf}`,
          responsibility: "Token exclusion check",
          owner_user_uid: aliceUid,
          project_grants: [
            {
              project_uid: projectUid,
              role: "viewer",
              granted_actions: ["tasks"],
              allow_export: false,
              allow_delete_own: false,
            },
          ],
          rest_enabled: true,
          mcp_enabled: false,
          ttl_days: 30,
        },
        headers: adminHeaders,
      });
      expect(agentRes.status(), await agentRes.text()).toBe(201);
      const agentJson = (await agentRes.json()) as {
        issued_tokens_once: Array<{ channel: string; raw_token_once: string }>;
      };
      const rawAgentToken = agentJson.issued_tokens_once.find((t) => t.channel === "rest")!
        .raw_token_once;

      // 3. Archive the project and verify it can still be exported via /settings/migration -> export sub-tab
      const archRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/archive`, {
        data: {},
        headers: adminHeaders,
      });
      expect(archRes.status(), await archRes.text()).toBe(200);

      await page.goto(`${BASE}/settings/migration`);
      await expect(page.getByTestId("migration-settings-panel")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("migration-subtab-export").click();
      await expect(page.getByTestId("project-export-panel")).toBeVisible({ timeout: 15000 });

      await page.getByTestId("export-project-select").selectOption(projectUid);
      const createExpP = page.waitForResponse(
        (r) =>
          r.url().includes(`/api/v1/projects/${projectUid}/exports`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("create-project-export-btn").click();
      const createExpRes = await createExpP;
      expect(createExpRes.status(), await createExpRes.text()).toBe(201);
      const createdExport = (await createExpRes.json()) as {
        export_uid: string;
        excluded_categories: string[];
      };
      const exportUid = createdExport.export_uid;
      expect(exportUid).toBeTruthy();

      await expect(page.getByTestId(`export-row-${exportUid}`)).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId(`export-excluded-${exportUid}`)).toBeVisible();
      const excludedText = (
        await page.getByTestId(`export-excluded-${exportUid}`).textContent()
      )?.toLowerCase() ?? "";
      expect(excludedText).toContain("credential");

      // Download package bytes & verify zero plaintext secret or private AI session title leakage
      const dlRes = await page.request.get(
        `${BASE}/api/v1/projects/${projectUid}/exports/${exportUid}/download`,
      );
      expect(dlRes.status()).toBe(200);
      expect(dlRes.headers()["x-export-sha256"]).toBeTruthy();
      const dlText = (await dlRes.body()).toString("utf8");
      expect(dlText).not.toContain(rawAgentToken);
      expect(dlText).not.toContain(privateAiTitle);

      // 4. Verify export package manifest & checksums via UI
      await page.getByTestId(`verify-export-${exportUid}`).click();
      await expect(page.getByTestId("export-verify-result")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("export-verify-result")).toHaveAttribute(
        "data-verify-ok",
        "true",
      );

      // 5. Re-import package -> starts in pending_permission_confirm -> explicitly confirm permissions -> completed
      const reimportP = page.waitForResponse(
        (r) => r.url().endsWith("/api/v1/projects/exports/import") && r.request().method() === "POST",
      );
      await page.getByTestId(`reimport-export-${exportUid}`).click();
      const reimportRes = await reimportP;
      expect(reimportRes.status(), await reimportRes.text()).toBe(201);
      const importBatch = (await reimportRes.json()) as {
        import_uid: string;
        target_project_uid: string;
        status: string;
      };
      const importUid = importBatch.import_uid;
      const targetProjectUid = importBatch.target_project_uid;
      expect(importBatch.status).toBe("pending_permission_confirm");

      const batchRow = page.getByTestId(`import-batch-${importUid}`);
      await expect(batchRow).toBeVisible({ timeout: 15000 });
      await expect(batchRow).toHaveAttribute("data-import-status", "pending_permission_confirm");

      const confirmP = page.waitForResponse(
        (r) =>
          r.url().includes(`/api/v1/projects/imports/${importUid}/confirm-permissions`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`confirm-import-perms-${importUid}`).click();
      expect((await confirmP).status()).toBe(200);
      await expect(batchRow).toHaveAttribute("data-import-status", "completed", { timeout: 15000 });

      // Verify imported project has restored tables (with relation field), files, and ZERO private AI sessions
      const impTablesRes = await page.request.get(
        `${BASE}/api/v1/projects/${targetProjectUid}/tables`,
      );
      expect(impTablesRes.status()).toBe(200);
      const impTables = ((await impTablesRes.json()) as { tables: Array<{ table_uid: string; name: string }> })
        .tables;
      expect(impTables.length).toBeGreaterThanOrEqual(2);

      // Verify at least one table contains a restored relation field
      let foundRelation = false;
      for (const tbl of impTables) {
        const tdRes = await page.request.get(
          `${BASE}/api/v1/projects/${targetProjectUid}/tables/${tbl.table_uid}`,
        );
        if (tdRes.status() === 200) {
          const tdJson = (await tdRes.json()) as { table: { fields: ApiFieldDef[] } };
          if (tdJson.table.fields.some((f) => f.field_type === "relation")) {
            foundRelation = true;
            break;
          }
        }
      }
      expect(foundRelation).toBe(true);

      const impFilesRes = await page.request.get(
        `${BASE}/api/v1/projects/${targetProjectUid}/files`,
      );
      expect(impFilesRes.status()).toBe(200);
      const impFiles = ((await impFilesRes.json()) as { files: Array<{ name: string }> }).files;
      expect(impFiles.some((f) => f.name.includes(`spec-${suf}.txt`))).toBe(true);

      const impAiRes = await page.request.get(
        `${BASE}/api/v1/ai/sessions?project_uid=${encodeURIComponent(targetProjectUid)}`,
      );
      if (impAiRes.status() === 200) {
        const impAiJson = (await impAiRes.json()) as {
          sessions?: Array<{ title: string }>;
        };
        expect((impAiJson.sessions ?? []).some((s) => s.title === privateAiTitle)).toBe(false);
      }

      // Axe check on Export/Import sub-tab (zh-CN desktop)
      await runAxe(page);

      // 6. Soft-delete a task in the active target project -> switch to Recycle Bin sub-tab -> inspect 30d retention & location -> restore!
      const delTaskCreate = await page.request.post(
        `${BASE}/api/v1/projects/${targetProjectUid}/tasks`,
        {
          data: { title: `Recycle Me Task ${suf}` },
          headers: adminHeaders,
        },
      );
      expect([200, 201]).toContain(delTaskCreate.status());
      const recycleTaskUid = ((await delTaskCreate.json()) as { task_uid: string }).task_uid;

      const softDelRes = await page.request.post(
        `${BASE}/api/v1/projects/${targetProjectUid}/tasks/${recycleTaskUid}/delete`,
        { data: {}, headers: adminHeaders },
      );
      expect([200, 204]).toContain(softDelRes.status());

      await page.getByTestId("migration-subtab-recycle").click();
      await expect(page.getByTestId("recycle-bin-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("recycle-retention-notice")).toContainText("30");

      const recycleRow = page.getByTestId(`recycle-row-task-${recycleTaskUid}`);
      await expect(recycleRow).toBeVisible({ timeout: 15000 });
      await expect(recycleRow).toContainText(`Recycle Me Task ${suf}`);

      // Axe check on Recycle Bin sub-tab (zh-CN desktop)
      await runAxe(page);

      const restoreP = page.waitForResponse(
        (r) =>
          r.url().includes(`/api/v1/recycle-bin/task/${recycleTaskUid}/restore`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`recycle-restore-${recycleTaskUid}`).click();
      expect((await restoreP).status()).toBe(200);
      await expect(recycleRow).toHaveCount(0, { timeout: 15000 });

      // Confirm task is back in project tasks workspace
      const wsAfterRes = await page.request.get(
        `${BASE}/api/v1/projects/${targetProjectUid}/tasks/workspace`,
      );
      expect(wsAfterRes.status()).toBe(200);
      const wsAfterText = await wsAfterRes.text();
      expect(wsAfterText).toContain(recycleTaskUid);

      // 7. Bilingual EN + 390x844 mobile viewport axe checks on both Export/Import and Recycle Bin sub-tabs
      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "en" },
        headers: adminHeaders,
      });
      await page.setViewportSize({ width: 390, height: 844 });
      await page.goto(`${BASE}/settings/migration`);
      await expect(page.getByTestId("migration-settings-panel")).toBeVisible({ timeout: 15000 });

      await page.getByTestId("migration-subtab-export").click();
      await expect(page.getByTestId("project-export-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("project-export-panel")).toContainText(
        "Project Export Package",
      );
      await runAxe(page);

      await page.getByTestId("migration-subtab-recycle").click();
      await expect(page.getByTestId("recycle-bin-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("recycle-retention-notice")).toContainText("30 days");
      await runAxe(page);
    } finally {
      await ctx.close();
    }
  });
});

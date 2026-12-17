import { expect, test } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const BASE = process.env.NOOKREL_E2E_BASE_URL ?? "http://127.0.0.1:18080";
const INIT_TOKEN = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";
const CANARY = "ALPHA_DOM_CANARY_4921";

async function runAxe(page: import("@playwright/test").Page) {
  await page.addScriptTag({ content: axeSource });
  const results = await page.evaluate(async () => {
    // @ts-expect-error axe injected globally
    return await window.axe.run();
  });
  expect(results.violations, JSON.stringify(results.violations)).toEqual([]);
}

async function activateMemberSession(
  page: import("@playwright/test").Page,
  origin: string,
  username: string,
  initialPassword: string,
  finalPassword: string,
): Promise<{ csrf_token: string; user_uid: string }> {
  const l1 = await page.request.post(`${BASE}/api/v1/auth/login`, {
    data: { identifier: username, password: initialPassword },
    headers: { origin },
  });
  expect(l1.status(), await l1.text()).toBe(200);
  const st1 = (await (await page.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
    csrf_token?: string;
  };
  const pw = await page.request.post(`${BASE}/api/v1/auth/password/change`, {
    data: { current_password: initialPassword, new_password: finalPassword },
    headers: { origin, "X-CSRF-Token": String(st1.csrf_token ?? "") },
  });
  expect(pw.status(), await pw.text()).toBe(200);
  const l2 = await page.request.post(`${BASE}/api/v1/auth/login`, {
    data: { identifier: username, password: finalPassword },
    headers: { origin },
  });
  expect(l2.status(), await l2.text()).toBe(200);
  const st2 = (await (await page.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
    csrf_token?: string;
    user?: { user_uid: string };
  };
  return {
    csrf_token: String(st2.csrf_token ?? ""),
    user_uid: String(st2.user?.user_uid ?? ""),
  };
}

test.describe("T152 Cross-Page Browser Security, Isolation, Zero-Leakage & Storage Hygiene Audit", () => {
  test("verifies zero DOM/network canary leaks across nav/search/direct URLs for beta_editor, beta_viewer & non_member, bilingual zh-CN/en 0 axe violations, and logout storage hygiene", async ({
    browser,
  }) => {
    test.setTimeout(120_000);
    const origin = new URL(BASE).origin;
    const adminCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const betaEditorCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const betaViewerCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const nonMemberCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });

    const adminPage = await adminCtx.newPage();
    const betaEditorPage = await betaEditorCtx.newPage();
    const betaViewerPage = await betaViewerCtx.newPage();
    const nonMemberPage = await nonMemberCtx.newPage();

    try {
      // 1. Bootstrap or login as root_admin and enforce zh-CN
      const st0 = await (await adminPage.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        const sr = await adminPage.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T152 Team",
            admin_username: "admin152",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
        expect([201, 409]).toContain(sr.status());
      }

      let loggedIn = false;
      for (const candidate of [
        "admin152",
        "admin151",
        "admin149",
        "admin147",
        "admin146",
        "admin145",
        "admin144",
        "admin143",
        "admin48",
        "admin",
      ]) {
        const lr = await adminPage.request.post(`${BASE}/api/v1/auth/login`, {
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
        await adminPage.request.get(`${BASE}/api/v1/auth/status`)
      ).json()) as { csrf_token?: string };
      const adminHeaders = { origin, "X-CSRF-Token": String(adminStatus.csrf_token ?? "") };

      await adminPage.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers: adminHeaders,
      });

      // 2. Seed Private Project Alpha (root_admin ONLY) with ALPHA_DOM_CANARY_4921 across all resource kinds
      const suf = Date.now().toString().slice(-6);
      const alphaProjRes = await adminPage.request.post(`${BASE}/api/v1/projects`, {
        data: {
          name: `Alpha Private ${CANARY} ${suf}`,
          description: `Confidential Alpha description ${CANARY}`,
          visibility: "private",
        },
        headers: adminHeaders,
      });
      expect(alphaProjRes.status(), await alphaProjRes.text()).toBe(201);
      const alphaUid = ((await alphaProjRes.json()) as { project: { project_uid: string } }).project
        .project_uid;

      // Alpha task
      const alphaTaskRes = await adminPage.request.post(
        `${BASE}/api/v1/projects/${alphaUid}/tasks`,
        {
          data: { title: `Alpha Secret Task ${CANARY}` },
          headers: adminHeaders,
        },
      );
      expect([200, 201]).toContain(alphaTaskRes.status());

      // Alpha document v1 -> updated to v2 (both containing canary)
      const alphaDocRes = await adminPage.request.post(
        `${BASE}/api/v1/projects/${alphaUid}/docs`,
        {
          data: {
            title: `Alpha Secret Doc ${CANARY}`,
            blocks: [
              {
                block_type: "paragraph",
                attrs: {},
                content: [{ type: "text", text: `History v1 secret ${CANARY}` }],
              },
            ],
          },
          headers: adminHeaders,
        },
      );
      expect([200, 201]).toContain(alphaDocRes.status());

      // Alpha structured table + record
      const alphaTblRes = await adminPage.request.post(
        `${BASE}/api/v1/projects/${alphaUid}/tables`,
        {
          data: {
            name: `Alpha Table ${CANARY}`,
            fields: [{ name: "SecretTitle", field_type: "text", is_primary: true }],
          },
          headers: adminHeaders,
        },
      );
      expect(alphaTblRes.status(), await alphaTblRes.text()).toBe(201);
      const alphaTblJson = (await alphaTblRes.json()) as {
        table: { table_uid: string; fields: Array<{ field_uid: string }> };
      };
      const alphaTblUid = alphaTblJson.table.table_uid;
      const alphaPrimaryFieldUid = alphaTblJson.table.fields[0]!.field_uid;
      await adminPage.request.post(
        `${BASE}/api/v1/projects/${alphaUid}/tables/${alphaTblUid}/records`,
        {
          data: { values: { [alphaPrimaryFieldUid]: `Alpha Record ${CANARY}` } },
          headers: adminHeaders,
        },
      );

      // Alpha attachment uploaded via File Center UI
      await adminPage.goto(`${BASE}/projects/${alphaUid}/files`);
      await expect(adminPage.getByTestId("file-center-view")).toBeVisible({ timeout: 15000 });
      await adminPage.getByTestId("file-upload-input").setInputFiles({
        name: `alpha-secret-${suf}.txt`,
        mimeType: "text/plain",
        buffer: Buffer.from(`Alpha attachment content ${CANARY}`, "utf8"),
      });
      await expect(adminPage.getByTestId("files-list")).toContainText(`alpha-secret-${suf}.txt`, {
        timeout: 15000,
      });

      // 3. Seed Project Beta + beta_editor, beta_viewer, and non_member
      const betaProjRes = await adminPage.request.post(`${BASE}/api/v1/projects`, {
        data: { name: `Beta Team Project ${suf}`, description: "Authorized Beta project" },
        headers: adminHeaders,
      });
      expect(betaProjRes.status(), await betaProjRes.text()).toBe(201);
      const betaUid = ((await betaProjRes.json()) as { project: { project_uid: string } }).project
        .project_uid;

      const editorUser = `beta_ed_${suf}`;
      const viewerUser = `beta_vw_${suf}`;
      const nonMemberUser = `non_mem_${suf}`;

      const edCreate = await adminPage.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: { username: editorUser, password: "EditorPassword123!" },
        headers: adminHeaders,
      });
      expect(edCreate.status()).toBe(201);
      const editorUid = ((await edCreate.json()) as { user_uid: string }).user_uid;

      const vwCreate = await adminPage.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: { username: viewerUser, password: "ViewerPassword123!" },
        headers: adminHeaders,
      });
      expect(vwCreate.status()).toBe(201);
      const viewerUid = ((await vwCreate.json()) as { user_uid: string }).user_uid;

      const nmCreate = await adminPage.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: { username: nonMemberUser, password: "NonMemPassword123!" },
        headers: adminHeaders,
      });
      expect(nmCreate.status()).toBe(201);

      await adminPage.request.post(`${BASE}/api/v1/projects/${betaUid}/members`, {
        data: { subject_kind: "human", subject_uid: editorUid, role: "editor" },
        headers: adminHeaders,
      });
      await adminPage.request.post(`${BASE}/api/v1/projects/${betaUid}/members`, {
        data: { subject_kind: "human", subject_uid: viewerUid, role: "viewer" },
        headers: adminHeaders,
      });

      const editorSession = await activateMemberSession(
        betaEditorPage,
        origin,
        editorUser,
        "EditorPassword123!",
        "EditorPassword456!",
      );
      const viewerSession = await activateMemberSession(
        betaViewerPage,
        origin,
        viewerUser,
        "ViewerPassword123!",
        "ViewerPassword456!",
      );
      const nonMemberSession = await activateMemberSession(
        nonMemberPage,
        origin,
        nonMemberUser,
        "NonMemPassword123!",
        "NonMemPassword456!",
      );

      // 4. Attach network response listeners for ALL non-Alpha users and audit zero leaks across all views & routes
      const auditedRoles = [
        { name: "beta_editor", page: betaEditorPage, session: editorSession, checkAxe: true },
        { name: "beta_viewer", page: betaViewerPage, session: viewerSession, checkAxe: false },
        { name: "non_member", page: nonMemberPage, session: nonMemberSession, checkAxe: false },
      ];

      for (const role of auditedRoles) {
        const leakedApiResponses: string[] = [];
        const pendingReads: Array<Promise<void>> = [];

        role.page.on("response", (resp) => {
          const url = resp.url();
          const ct = resp.headers()["content-type"] ?? "";
          if (
            !url.includes("/api/") ||
            url.includes("/events/stream") ||
            ct.includes("text/event-stream")
          ) {
            return;
          }
          pendingReads.push(
            resp
              .text()
              .then((body) => {
                if (url.includes("/api/v1/search")) {
                  try {
                    const parsed = JSON.parse(body) as { hits?: unknown[] };
                    if (JSON.stringify(parsed.hits ?? []).includes(CANARY)) {
                      leakedApiResponses.push(`${role.name} ${resp.status()} ${url}`);
                    }
                  } catch {
                    if (body.includes(CANARY)) {
                      leakedApiResponses.push(`${role.name} ${resp.status()} ${url}`);
                    }
                  }
                } else if (body.includes(CANARY)) {
                  leakedApiResponses.push(`${role.name} ${resp.status()} ${url}`);
                }
              })
              .catch(() => {
                // Ignore binary/aborted streams
              }),
          );
        });

        await role.page.request.post(`${BASE}/api/v1/auth/locale`, {
          data: { locale: "zh-CN" },
          headers: { origin, "X-CSRF-Token": role.session.csrf_token },
        });

        // Visit main navigation areas: /projects, /mine, /activity, /progress
        for (const navPath of ["/projects", "/mine", "/activity", "/progress"]) {
          await role.page.goto(`${BASE}${navPath}`);
          await expect(role.page.getByTestId("tool-avatar")).toBeVisible({ timeout: 15000 });
          const bodyText = await role.page.evaluate(() => document.body.innerText);
          expect(bodyText, `${role.name} DOM leak on ${navPath}`).not.toContain(CANARY);
        }

        // Open Notifications drawer -> assert zero canary leakage
        await role.page.getByTestId("tool-notifications").click();
        await role.page.waitForTimeout(300);
        const notifText = await role.page.evaluate(() => document.body.innerText);
        expect(notifText, `${role.name} DOM leak in notifications`).not.toContain(CANARY);
        await role.page.getByTestId("tool-notifications").click();

        // Open Global Search & search directly for ALPHA_DOM_CANARY_4921 -> assert 0 hits & 0 leaks
        await role.page.getByTestId("tool-search").click();
        await expect(role.page.getByTestId("search-query-input")).toBeVisible({ timeout: 15000 });
        await role.page.getByTestId("search-query-input").fill(CANARY);
        const searchRespP = role.page.waitForResponse(
          (r) => r.url().includes("/api/v1/search") && r.request().method() === "GET",
        );
        await role.page.getByTestId("search-submit-btn").click();
        const searchResp = await searchRespP;
        expect(searchResp.status()).toBe(200);
        const searchJson = (await searchResp.json()) as { total: number; hits: unknown[] };
        expect(searchJson.hits.length, `${role.name} search must return 0 Alpha hits`).toBe(0);
        await role.page.getByTestId("search-close-btn").click();

        // Direct-URL navigation to Alpha project & sub-views -> localized not_found/forbidden + zero leaks
        for (const alphaPath of [
          `/projects/${alphaUid}`,
          `/projects/${alphaUid}/docs`,
          `/projects/${alphaUid}/tables`,
          `/projects/${alphaUid}/files`,
        ]) {
          await role.page.goto(`${BASE}${alphaPath}`);
          await expect(
            role.page.locator('[data-testid="view-state-not_found"], [data-testid="view-state-forbidden"]').first(),
          ).toBeVisible({ timeout: 15000 });
          const alphaDom = await role.page.evaluate(() => document.body.innerText);
          expect(alphaDom, `${role.name} DOM leak on ${alphaPath}`).not.toContain(CANARY);
        }

        if (role.checkAxe) {
          await runAxe(role.page);
        }

        // Direct-URL navigation to admin settings URLs -> forbidden + zero leaks
        for (const adminPath of [
          "/settings/status",
          "/settings/backups",
          "/settings/agents",
          "/settings/models",
          "/settings/members",
        ]) {
          await role.page.goto(`${BASE}${adminPath}`);
          await expect(role.page.getByTestId("view-state-forbidden")).toBeVisible({
            timeout: 15000,
          });
          const adminDom = await role.page.evaluate(() => document.body.innerText);
          expect(adminDom, `${role.name} DOM leak on ${adminPath}`).not.toContain(CANARY);
        }

        if (role.checkAxe) {
          await runAxe(role.page);

          // Bilingual EN check on Alpha direct-URL denial + admin forbidden view with 0 axe violations
          await role.page.request.post(`${BASE}/api/v1/auth/locale`, {
            data: { locale: "en" },
            headers: { origin, "X-CSRF-Token": role.session.csrf_token },
          });
          await role.page.goto(`${BASE}/projects/${alphaUid}`);
          await expect(
            role.page.locator('[data-testid="view-state-not_found"], [data-testid="view-state-forbidden"]').first(),
          ).toBeVisible({ timeout: 15000 });
          await runAxe(role.page);

          await role.page.goto(`${BASE}/settings/status`);
          await expect(role.page.getByTestId("view-state-forbidden")).toBeVisible({
            timeout: 15000,
          });
          await runAxe(role.page);
        }

        // Verify browser storage contains zero Alpha canary
        const storageDump = await role.page.evaluate(() => {
          const ls = Object.entries(window.localStorage).map(([k, v]) => `${k}=${v}`).join("\n");
          const ss = Object.entries(window.sessionStorage).map(([k, v]) => `${k}=${v}`).join("\n");
          return `${ls}\n${ss}`;
        });
        expect(storageDump).not.toContain(CANARY);

        await Promise.all(pendingReads);
        expect(leakedApiResponses, `${role.name} network canary leaks`).toEqual([]);
      }

      // 5. Logout storage hygiene: seed account-scoped localStorage drafts/prefs + sessionStorage -> logout -> verify cleared!
      await betaEditorPage.goto(`${BASE}/projects`);
      await expect(betaEditorPage.getByTestId("tool-avatar")).toBeVisible({ timeout: 15000 });
      await betaEditorPage.evaluate((uid) => {
        window.localStorage.setItem(
          `nookrel:draft:v1:${encodeURIComponent(uid)}:doc:hygiene`,
          JSON.stringify({ accountUid: uid, resourceKey: "doc:hygiene", content: "temp draft", updatedAtMs: Date.now() }),
        );
        window.localStorage.setItem(`nookrel.projects.viewMode.${uid}`, "list");
        window.sessionStorage.setItem("nookrel_temp_cache", "sensitive_ephemeral");
      }, editorSession.user_uid);

      await betaEditorPage.getByTestId("tool-avatar").click();
      await betaEditorPage.getByTestId("logout-single").click();
      await expect(betaEditorPage.getByTestId("login-form")).toBeVisible({ timeout: 15000 });

      const afterLogoutStorage = await betaEditorPage.evaluate((uid) => {
        const lsKeys = Object.keys(window.localStorage).filter(
          (k) =>
            k.startsWith("nookrel:draft:") ||
            k.startsWith("nookrel.projects.viewMode.") ||
            k.includes(uid),
        );
        const ssKeys = Object.keys(window.sessionStorage);
        return { lsKeys, ssKeys };
      }, editorSession.user_uid);

      expect(afterLogoutStorage.lsKeys).toEqual([]);
      expect(afterLogoutStorage.ssKeys).toEqual([]);
    } finally {
      await nonMemberCtx.close();
      await betaViewerCtx.close();
      await betaEditorCtx.close();
      await adminCtx.close();
    }
  });
});

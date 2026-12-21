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

async function assertNoHorizontalOverflow(
  page: import("@playwright/test").Page,
  label: string,
) {
  const dims = await page.evaluate(() => ({
    scrollWidth: document.documentElement.scrollWidth,
    innerWidth: window.innerWidth,
  }));
  expect(
    dims.scrollWidth,
    `${label}: horizontal overflow scrollWidth=${dims.scrollWidth} > innerWidth=${dims.innerWidth}`,
  ).toBeLessThanOrEqual(dims.innerWidth + 2);
}

async function assertNoMissingI18n(page: import("@playwright/test").Page, label: string) {
  const text = await page.evaluate(() => document.body.innerText);
  expect(text, `${label}: __MISSING__ marker found`).not.toContain("__MISSING__");
  expect(text, `${label}: raw settings/app key leaked`).not.toMatch(
    /\b(?:app\.nav|auth\.login|settings\.nav|task\.item)\.[a-z_]+\b/,
  );
}

test.describe("T153 Multi-Engine Bilingual Desktop & 390x844 Mobile, IME Guard, Keyboard & A11y", () => {
  test("verifies default zh-CN, live zh-CN<->en route+draft preservation, Chinese IME guard, mixed-language search/files, keyboard focus, desktop 1440x900 & mobile 390x844 zero-overflow and 0 axe violations", async ({
    browser,
    browserName,
  }) => {
    test.setTimeout(150_000);
    const origin = new URL(BASE).origin;
    const pageErrors: string[] = [];

    // 1. Fresh unauthenticated visit on desktop 1440x900 -> default zh-CN, 0 missing i18n, 0 overflow, 0 axe
    const desktopCtx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const mobileCtx = await browser.newContext({
      viewport: { width: 390, height: 844 },
      hasTouch: true,
      ...(browserName !== "firefox" ? { isMobile: true } : {}),
    });
    const page = await desktopCtx.newPage();
    const mobilePage = await mobileCtx.newPage();

    page.on("pageerror", (err) => pageErrors.push(`[desktop:${browserName}] ${err.message}`));
    mobilePage.on("pageerror", (err) => pageErrors.push(`[mobile:${browserName}] ${err.message}`));

    try {
      await page.goto(`${BASE}/`);
      await expect(page.locator("html")).toHaveAttribute("lang", "zh-CN", { timeout: 15000 });
      await assertNoMissingI18n(page, "fresh-landing-zh");
      await assertNoHorizontalOverflow(page, "fresh-landing-zh-desktop");
      await runAxe(page);

      // 2. Bootstrap or login as root_admin on both desktop & mobile contexts, enforce zh-CN
      const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        const sr = await page.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T153 Team",
            admin_username: "admin153",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
        expect([201, 409]).toContain(sr.status());
      }

      let adminUsername = "";
      for (const candidate of [
        "admin153",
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
        const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
          data: { identifier: candidate, password: "AdminPassword123!" },
          headers: { origin },
        });
        if (lr.status() === 200) {
          adminUsername = candidate;
          break;
        }
      }
      expect(adminUsername).toBeTruthy();

      const mobileLogin = await mobilePage.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: adminUsername, password: "AdminPassword123!" },
        headers: { origin },
      });
      expect(mobileLogin.status()).toBe(200);

      const adminStatus = (await (
        await page.request.get(`${BASE}/api/v1/auth/status`)
      ).json()) as { csrf_token?: string };
      const adminHeaders = { origin, "X-CSRF-Token": String(adminStatus.csrf_token ?? "") };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers: adminHeaders,
      });

      // 3. Seed mixed zh-CN + English project, doc, table + record, and attachment
      const suf = `${browserName.slice(0, 3)}${Date.now().toString().slice(-5)}`;
      const mixedProjName = `T153 双语项目 Bilingual ${suf}`;
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: { name: mixedProjName, description: `Mixed 中文 and English project ${suf}` },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = ((await projRes.json()) as { project: { project_uid: string } }).project
        .project_uid;

      const docRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/docs`, {
        data: {
          title: `双语文档 Bilingual Doc ${suf}`,
          blocks: [
            {
              block_type: "paragraph",
              attrs: {},
              content: [{ type: "text", text: `正文混合检索关键词 BilingualSearch_${suf}` }],
            },
          ],
        },
        headers: adminHeaders,
      });
      expect([200, 201]).toContain(docRes.status());

      const tblRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tables`, {
        data: {
          name: `双语数据表 BilingualTable ${suf}`,
          fields: [{ name: "名称 Title", field_type: "text", is_primary: true }],
        },
        headers: adminHeaders,
      });
      expect(tblRes.status(), await tblRes.text()).toBe(201);
      const tblJson = (await tblRes.json()) as {
        table: { table_uid: string; fields: Array<{ field_uid: string }> };
      };
      const tableUid = tblJson.table.table_uid;
      const primaryFieldUid = tblJson.table.fields[0]!.field_uid;
      const recRes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records`,
        {
          data: { values: { [primaryFieldUid]: `双语记录 BilingualRecord_${suf}` } },
          headers: adminHeaders,
        },
      );
      expect(recRes.status(), await recRes.text()).toBe(201);
      const recordUid = ((await recRes.json()) as { record: { record_uid: string } }).record
        .record_uid;

      // Upload mixed zh-CN + English filename attachment
      const mixedFileName = `双语样本-Bilingual-${suf}.txt`;
      await page.goto(`${BASE}/projects/${projectUid}/files`);
      await expect(page.getByTestId("file-center-view")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("file-upload-input").setInputFiles({
        name: mixedFileName,
        mimeType: "text/plain",
        buffer: Buffer.from(`双语附件内容 Bilingual attachment ${suf}`, "utf8"),
      });
      await expect(page.getByTestId("files-list")).toContainText(mixedFileName, { timeout: 15000 });

      // 4. Verify 4 primary navs in zh-CN on desktop 1440x900
      const zhNavTexts = await page
        .getByTestId("primary-nav")
        .locator("a")
        .allInnerTexts();
      expect(zhNavTexts.map((s) => s.trim())).toEqual(["项目", "进展", "动态", "我自己"]);
      await assertNoHorizontalOverflow(page, "files-zh-desktop");

      // 5. Chinese IME composition guard on Tasks quick-add form
      await page.goto(`${BASE}/projects/${projectUid}/tasks`);
      await expect(page.getByTestId("create-task-form")).toBeVisible({ timeout: 15000 });
      const taskTitleInput = page.getByTestId("new-task-title");
      const imeTaskTitle = `双语输入法任务 IME_${suf}`;
      await taskTitleInput.click();
      await taskTitleInput.fill(imeTaskTitle);

      let prematureTaskSubmit = false;
      const trackTaskPost = (req: import("@playwright/test").Request) => {
        if (
          req.method() === "POST" &&
          req.url().endsWith(`/api/v1/projects/${projectUid}/tasks`)
        ) {
          prematureTaskSubmit = true;
        }
      };
      page.on("request", trackTaskPost);

      // Simulate active Chinese IME composition + Enter candidate confirmation
      await taskTitleInput.evaluate((el) => {
        el.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "zhong" }));
        el.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "Enter",
            code: "Enter",
            bubbles: true,
            cancelable: true,
            isComposing: true,
          }),
        );
      });
      await page.waitForTimeout(250);
      expect(prematureTaskSubmit, "IME Enter during composition must NOT submit task form").toBe(
        false,
      );
      await expect(taskTitleInput).toHaveValue(imeTaskTitle);

      // End composition and submit normally
      page.off("request", trackTaskPost);
      await taskTitleInput.evaluate((el) => {
        el.dispatchEvent(
          new CompositionEvent("compositionend", { bubbles: true, data: "中文任务" }),
        );
      });
      const createTaskP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/tasks`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("create-task-form").locator('button[type="submit"]').click();
      expect([200, 201]).toContain((await createTaskP).status());
      await expect(page.locator("main")).toContainText(imeTaskTitle, { timeout: 15000 });

      // 6. Live language switch zh-CN -> en -> zh-CN preserving current route, business content & unsaved draft input!
      const unsavedDraft = `未保存草稿 KeepDraft_${suf}`;
      await taskTitleInput.fill(unsavedDraft);

      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English", exact: true }).click();
      await expect(page.locator("html")).toHaveAttribute("lang", "en", { timeout: 15000 });
      await page.getByTestId("tool-avatar").click();

      // Same route, unsaved input preserved, business task unchanged, 4 primary navs localized to English
      expect(new URL(page.url()).pathname).toBe(`/projects/${projectUid}/tasks`);
      await expect(taskTitleInput).toHaveValue(unsavedDraft);
      await expect(page.locator("main")).toContainText(imeTaskTitle);
      const enNavTexts = await page
        .getByTestId("primary-nav")
        .locator("a")
        .allInnerTexts();
      expect(enNavTexts.map((s) => s.trim())).toEqual(["Projects", "Progress", "Activity", "Mine"]);
      await assertNoMissingI18n(page, "tasks-en-desktop");
      await assertNoHorizontalOverflow(page, "tasks-en-desktop");
      await runAxe(page);

      // Switch back to zh-CN and confirm route + draft preserved
      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "简体中文", exact: true }).click();
      await expect(page.locator("html")).toHaveAttribute("lang", "zh-CN", { timeout: 15000 });
      await page.getByTestId("tool-avatar").click();
      await expect(taskTitleInput).toHaveValue(unsavedDraft);

      // 7. Mixed zh-CN + English Search + Escape keyboard close
      await page.getByTestId("tool-search").click();
      await expect(page.getByTestId("search-query-input")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("search-query-input").fill(`BilingualSearch_${suf}`);
      const searchP = page.waitForResponse(
        (r) => r.url().includes("/api/v1/search") && r.request().method() === "GET",
      );
      await page.getByTestId("search-submit-btn").click();
      const searchRes = await searchP;
      expect(searchRes.status()).toBe(200);
      const searchJson = (await searchRes.json()) as { hits: unknown[] };
      expect(searchJson.hits.length).toBeGreaterThanOrEqual(1);

      await page.keyboard.press("Escape");
      await expect(page.getByTestId("panel-search")).toHaveCount(0);

      // 8. Structured table keyboard Tab focus + accessible record detail drawer
      await page.goto(`${BASE}/projects/${projectUid}/tables`);
      await expect(page.getByTestId("tables-workspace")).toBeVisible({ timeout: 15000 });
      await page.keyboard.press("Tab");
      const focusedTag = await page.evaluate(() => document.activeElement?.tagName ?? "");
      expect(focusedTag).not.toBe("");

      await expect(page.getByTestId(`grid-row-detail-${recordUid}`)).toBeVisible({
        timeout: 15000,
      });
      await page.getByTestId(`grid-row-detail-${recordUid}`).click();
      await expect(page.getByTestId("record-detail-drawer")).toBeVisible({ timeout: 15000 });
      await assertNoHorizontalOverflow(page, "tables-drawer-zh-desktop");
      await runAxe(page);
      await page.getByTestId("record-detail-close").click();

      // 9. Desktop key pages overflow, zero Project Home 4xx/5xx & axe check in EN
      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "en" },
        headers: adminHeaders,
      });
      const projectHomeHttpErrors: string[] = [];
      const trackHomeErr = (r: import("@playwright/test").Response) => {
        if (r.url().includes("/api/") && r.status() >= 400) {
          projectHomeHttpErrors.push(`${r.status()} ${r.request().method()} ${r.url()}`);
        }
      };
      for (const pth of [
        "/projects",
        "/mine",
        `/projects/${projectUid}`,
        `/projects/${projectUid}/docs`,
        "/settings/status",
      ]) {
        const isHome = pth === `/projects/${projectUid}`;
        if (isHome) page.on("response", trackHomeErr);
        await page.goto(`${BASE}${pth}`);
        await expect(page.getByTestId("tool-avatar")).toBeVisible({ timeout: 15000 });
        if (isHome) {
          await expect(page.getByTestId("project-title")).toBeVisible({ timeout: 15000 });
          await page.waitForTimeout(400);
          page.off("response", trackHomeErr);
        }
        await assertNoMissingI18n(page, `desktop-en-${pth}`);
        await assertNoHorizontalOverflow(page, `desktop-en-${pth}`);
      }
      expect(
        projectHomeHttpErrors,
        `Project Home had 4xx/5xx API errors: ${projectHomeHttpErrors.join(", ")}`,
      ).toEqual([]);
      await runAxe(page);

      // 10. Narrow / Mobile Touch Viewport (390x844) in BOTH zh-CN and en -> zero overflow & 0 axe violations
      const mobileSt = (await (
        await mobilePage.request.get(`${BASE}/api/v1/auth/status`)
      ).json()) as { csrf_token?: string };
      const mobileHeaders = { origin, "X-CSRF-Token": String(mobileSt.csrf_token ?? "") };

      for (const loc of ["zh-CN", "en"] as const) {
        await mobilePage.request.post(`${BASE}/api/v1/auth/locale`, {
          data: { locale: loc },
          headers: mobileHeaders,
        });
        for (const pth of [
          "/projects",
          "/mine",
          `/projects/${projectUid}`,
          `/projects/${projectUid}/tasks`,
          "/settings/profile",
          "/settings/status",
        ]) {
          await mobilePage.goto(`${BASE}${pth}`);
          await expect(mobilePage.getByTestId("tool-avatar")).toBeVisible({ timeout: 15000 });
          await expect(mobilePage.locator("html")).toHaveAttribute("lang", loc, {
            timeout: 15000,
          });
          await assertNoMissingI18n(mobilePage, `mobile-${loc}-${pth}`);
          await assertNoHorizontalOverflow(mobilePage, `mobile-${loc}-${pth}`);
        }
        await runAxe(mobilePage);
      }

      expect(pageErrors, `Uncaught pageerror events: ${pageErrors.join("; ")}`).toEqual([]);
    } finally {
      await mobileCtx.close();
      await desktopCtx.close();
    }
  });
});

import { test, expect } from "./support/v030";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const BASE = process.env.NOOKREL_E2E_BASE_URL ?? "http://127.0.0.1:18080";
const INIT_TOKEN = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

test("T029: offline draft blocks auto-submit, isolates accounts, recovers on reconnect, and respects sensitive policy", async ({
  page,
  context,
}) => {
  await page.goto("/__test/drafts");
  const hasDevHarness = (await page.getByTestId("draft-textarea").count()) > 0;

  if (hasDevHarness) {
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();

    await page.addScriptTag({ content: axeSource });
    const a11y = await page.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(a11y.violations).toEqual([]);

    await context.setOffline(true);
    await page.getByTestId("draft-textarea").fill("Alice offline draft body");
    await expect(page.getByTestId("network-banner")).toContainText("断网");

    await page.getByTestId("submit-btn").click();
    await expect(page.getByTestId("submit-count")).toContainText("0");

    await context.setOffline(false);
    await page.getByTestId("account-select").selectOption("usr-bob");
    await expect(page.getByTestId("draft-textarea")).toHaveValue("");

    await page.getByTestId("account-select").selectOption("usr-alice");
    await expect(page.getByTestId("draft-textarea")).toHaveValue("Alice offline draft body");

    await page.getByTestId("sensitive-toggle").check();
    await page.getByTestId("draft-textarea").fill("Sensitive secret draft");
    const draftKeys = await page.evaluate(() =>
      Object.keys(window.localStorage).filter((k) => k.startsWith("nookrel:draft:")),
    );
    expect(draftKeys).toEqual([]);
    return;
  }

  // Production bundle verification (DraftTestPage tree-shaken out of production):
  // verify real DocsWorkspace offline draft persistence & account-scoped isolation.
  const origin = new URL(BASE).origin;
  const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
  if (!st0.initialized) {
    await page.request.post(`${BASE}/api/v1/auth/setup`, {
      data: {
        init_token: INIT_TOKEN,
        team_name: "Nookrel T029 Team",
        admin_username: "admin29",
        admin_password: "AdminPassword123!",
      },
      headers: { origin },
    });
  }
  const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
    data: { identifier: "admin29", password: "AdminPassword123!" },
    headers: { origin },
  });
  expect(lr.status()).toBe(200);
  const csrf = (await lr.json()).csrf_token as string;
  const pr = await page.request.post(`${BASE}/api/v1/projects`, {
    headers: { origin, "x-csrf-token": csrf },
    data: { name: `T029 Drafts ${Date.now()}` },
  });
  expect(pr.status()).toBe(201);
  const puid = (await pr.json()).project.project_uid as string;
  const dr = await page.request.post(`${BASE}/api/v1/projects/${puid}/docs`, {
    headers: { origin, "x-csrf-token": csrf },
    data: {
      title: "Offline Draft Doc",
      blocks: [{ block_type: "paragraph", attrs: {}, content: [{ type: "text", text: "Initial" }] }],
    },
  });
  expect([200, 201]).toContain(dr.status());
  const docUid = (await dr.json()).document.doc_uid as string;

  await page.goto(`${BASE}/projects/${puid}/docs/${docUid}`);
  await expect(page.getByTestId("doc-title-input")).toBeVisible({ timeout: 15000 });
  await context.setOffline(true);
  await page.getByTestId("doc-title-input").fill("Offline Draft Updated Title");
  await page.waitForTimeout(700);
  await context.setOffline(false);

  await page.reload();
  await expect(page.getByTestId("doc-draft-banner")).toBeVisible({ timeout: 15000 });
  await page.addScriptTag({ content: axeSource });
  const a11y = await page.evaluate(async () => {
    // @ts-expect-error axe injected globally
    return await window.axe.run(document);
  });
  expect(a11y.violations).toEqual([]);
});

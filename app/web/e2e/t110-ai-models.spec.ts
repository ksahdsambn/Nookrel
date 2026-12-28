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

test.describe("T110 Settings -> AI Models Panel", () => {
  test("manages outbound targets, model endpoints, key rotation, routing, bilingual + axe 0 violations, and admin-only access", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const page = await ctx.newPage();

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T110 Team",
          admin_username: "admin110",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    let loggedIn = false;
    for (const candidate of ["admin110", "admin106", "admin111", "admin114", "admin118", "admin"]) {
      const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: candidate, password: "AdminPassword123!" },
        headers: { origin },
      });
      if (loginRes.status() === 200) {
        loggedIn = true;
        break;
      }
    }
    expect(loggedIn).toBe(true);

    const statusAfterLogin = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    const csrfToken = String(statusAfterLogin.csrf_token ?? "");

    // Ensure admin locale is zh-CN before starting
    await page.request.post(`${BASE}/api/v1/auth/locale`, {
      data: { locale: "zh-CN" },
      headers: { origin, "X-CSRF-Token": csrfToken },
    });

    // 1. Navigate to /settings/models in zh-CN
    await page.goto(`${BASE}/settings/models`);
    await expect(page.getByTestId("settings-tab-models")).toBeVisible({ timeout: 15000 });
    await expect(page.getByTestId("ai-models-panel")).toBeVisible({ timeout: 15000 });
    await expect(page.getByRole("heading", { level: 2, name: "AI 模型与出站控制" })).toBeVisible();

    // 2. Outbound target allowlist is collapsed by default; expand it and approve 127.0.0.1:18080
    const outboundToggle = page.getByTestId("outbound-targets-toggle");
    await expect(outboundToggle).toHaveAttribute("aria-expanded", "false");
    await outboundToggle.click();
    await expect(outboundToggle).toHaveAttribute("aria-expanded", "true");
    await page.getByTestId("target-host-input").fill("127.0.0.1");
    await page.getByTestId("target-port-input").fill("18080");
    await page.getByTestId("target-allow-http").check();
    await page.getByTestId("target-allow-private").check();
    const targetRespP = page.waitForResponse(
      (r) => r.url().includes("/api/v1/ai/outbound-targets") && r.request().method() === "POST",
    );
    await page.getByTestId("target-add-btn").click();
    const targetResp = await targetRespP;
    expect(targetResp.status(), await targetResp.text()).toBe(201);
    await expect(page.getByTestId("outbound-targets-list")).toContainText("127.0.0.1:18080");

    // 3. Create a model endpoint with an API key; verify key_fingerprint + v1, and NO plaintext key in DOM
    const secretV1 = "sk-nookrel-e2e-secret-v1-998877";
    await page.getByTestId("model-name-input").fill("本地测试模型110");
    await page.getByTestId("model-adapter-select").selectOption("openai_compatible");
    await page.getByTestId("model-base-url-input").fill("http://127.0.0.1:18080/v1");
    await page.getByTestId("model-id-input").fill("mock-gpt-4o-mini");
    await page.getByTestId("model-api-key-input").fill(secretV1);
    await page.getByTestId("model-is-default-checkbox").check();

    const createModelRespP = page.waitForResponse(
      (r) => r.url().endsWith("/api/v1/ai/models") && r.request().method() === "POST",
    );
    await page.getByTestId("model-create-submit").click();
    const createModelResp = await createModelRespP;
    expect(createModelResp.status(), await createModelResp.text()).toBe(201);
    const createdModelBody = (await createModelResp.json()) as {
      model: { model_uid: string; key_fingerprint: string; key_version: number };
    };
    const modelUid = createdModelBody.model.model_uid;
    expect(createdModelBody.model.key_fingerprint.length).toBeGreaterThan(0);

    await expect(page.getByTestId(`model-row-${modelUid}`)).toBeVisible();
    await expect(page.getByTestId(`model-fingerprint-${modelUid}`)).toHaveText(
      createdModelBody.model.key_fingerprint,
    );
    await expect(page.getByTestId(`model-key-version-${modelUid}`)).toHaveText("v1");

    const htmlAfterCreate = await page.content();
    expect(htmlAfterCreate).not.toContain(secretV1);
    await expect(page.getByTestId("model-api-key-input")).toHaveValue("");

    // 4. Rotate the model key; verify v2 is shown and plaintext key is NOT in DOM
    const secretV2 = "sk-nookrel-e2e-secret-v2-665544";
    await page.getByTestId(`model-rotate-input-${modelUid}`).fill(secretV2);
    const rotateRespP = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/ai/models/${modelUid}/rotate-key`) && r.request().method() === "POST",
    );
    await page.getByTestId(`model-rotate-btn-${modelUid}`).click();
    const rotateResp = await rotateRespP;
    expect(rotateResp.status(), await rotateResp.text()).toBe(200);

    await expect(page.getByTestId(`model-key-version-${modelUid}`)).toHaveText("v2");
    const htmlAfterRotate = await page.content();
    expect(htmlAfterRotate).not.toContain(secretV1);
    expect(htmlAfterRotate).not.toContain(secretV2);
    await expect(page.getByTestId(`model-rotate-input-${modelUid}`)).toHaveValue("");

    // 5. Set purpose routing (chat) to the created model
    await page.getByTestId("route-select-chat").selectOption(modelUid);
    const routeRespP = page.waitForResponse(
      (r) => r.url().includes("/api/v1/ai/routing") && r.request().method() === "PUT",
    );
    await page.getByTestId("route-save-chat").click();
    const routeResp = await routeRespP;
    expect(routeResp.status(), await routeResp.text()).toBe(200);
    await expect(page.getByTestId("ai-models-info")).toBeVisible();
    await expect(page.getByTestId("route-select-chat")).toHaveValue(modelUid);

    // 6. Run axe-core in zh-CN, then switch to en and verify translations + axe 0 violations
    await runAxe(page);

    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();

    await expect(page.getByTestId("settings-tab-models")).toContainText("AI Models");
    await expect(
      page.getByRole("heading", { level: 2, name: "AI Models & Outbound Control" }),
    ).toBeVisible();
    await expect(
      page.getByRole("heading", { level: 3, name: "Approved Outbound Targets" }),
    ).toBeVisible();
    await expect(
      page.getByRole("heading", { level: 3, name: "Global Purpose Routing" }),
    ).toBeVisible();

    await runAxe(page);

    // 6b. Edit the model endpoint (name, adapter, model_id) and verify changes persist
    await page.getByTestId(`model-edit-${modelUid}`).click();
    await expect(page.getByTestId(`model-edit-form-${modelUid}`)).toBeVisible();
    await page.getByTestId(`model-edit-name-${modelUid}`).fill("Updated Model 110");
    await page.getByTestId(`model-edit-adapter-${modelUid}`).selectOption("anthropic_native");
    await page.getByTestId(`model-edit-model-id-${modelUid}`).fill("mock-claude-updated");
    const editModelRespP = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/ai/models/${modelUid}`) && r.request().method() === "PATCH",
    );
    await page.getByTestId(`model-edit-save-${modelUid}`).click();
    const editModelResp = await editModelRespP;
    expect(editModelResp.status(), await editModelResp.text()).toBe(200);
    await expect(page.getByTestId(`model-row-${modelUid}`)).toContainText("Updated Model 110");
    await expect(page.getByTestId(`model-row-${modelUid}`)).toContainText("anthropic_native");
    await expect(page.getByTestId(`model-row-${modelUid}`)).toContainText("mock-claude-updated");

    // 6c. Delete the model endpoint via inline confirmation bar and verify route resets cleanly
    await page.getByTestId(`model-delete-${modelUid}`).click();
    await expect(page.getByTestId(`model-delete-confirm-bar-${modelUid}`)).toBeVisible();
    const deleteModelRespP = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/ai/models/${modelUid}`) && r.request().method() === "DELETE",
    );
    await page.getByTestId(`model-delete-confirm-${modelUid}`).click();
    const deleteModelResp = await deleteModelRespP;
    expect(deleteModelResp.status(), await deleteModelResp.text()).toBe(200);
    await expect(page.getByTestId(`model-row-${modelUid}`)).toHaveCount(0);
    await expect(page.getByTestId("route-select-chat")).toHaveValue("");
    await runAxe(page);

    // 7. Create a regular member and verify they do NOT see the /settings/models admin tab
    const createMemberRes = await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
      data: {
        username: "member110",
        email: null,
        password: "MemberPassword123!",
      },
      headers: { origin, "X-CSRF-Token": csrfToken },
    });
    expect([200, 201, 409]).toContain(createMemberRes.status());

    const memberCtx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const memberPage = await memberCtx.newPage();
    const memberLoginRes = await memberPage.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "member110", password: "MemberPassword123!" },
      headers: { origin },
    });
    expect(memberLoginRes.status()).toBe(200);

    await memberPage.goto(`${BASE}/settings/profile`);
    await expect(memberPage.getByTestId("settings-tab-profile")).toBeVisible({ timeout: 15000 });
    await expect(memberPage.getByTestId("settings-tab-models")).toHaveCount(0);

    await memberPage.goto(`${BASE}/settings/models`);
    await expect(memberPage.getByTestId("settings-tab-models")).toHaveCount(0);
    await expect(memberPage.getByTestId("ai-models-panel")).toHaveCount(0);

    await memberCtx.close();
    await ctx.close();
  });
});

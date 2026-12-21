import { expect, test } from "@playwright/test";
import crypto from "node:crypto";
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

function signWebhookPayload(
  secret: string,
  timestampSecs: number,
  eventId: string,
  rawBody: string,
): string {
  const mac = crypto
    .createHmac("sha256", secret)
    .update(`${timestampSecs}.${eventId}.${rawBody}`)
    .digest("hex");
  return `sha256=${mac}`;
}

test.describe("T143 Bilingual Webhook Management, One-Time Secret, Test/Resend, Signed Inbound Deduplication & A11y", () => {
  test("verifies outbound webhook creation + one-time secret non-echo, test dispatch + manual resend, signed inbound dedupe, bilingual zh-CN/en & 390x844 axe 0 violations", async ({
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
            team_name: "Nookrel T143 Team",
            admin_username: "admin143",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
        expect(sr.status(), await sr.text()).toBe(201);
      }

      let loggedIn = false;
      for (const candidate of ["admin143", "admin142", "admin141", "admin140", "admin139", "admin"]) {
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

      const suf = Date.now().toString().slice(-6);
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: { name: `T143WebhookProj-${suf}`, description: "T143 Webhooks E2E" },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = ((await projRes.json()) as { project: { project_uid: string } }).project
        .project_uid;

      // 2. Navigate to /settings/api and open Webhooks section
      await page.goto(`${BASE}/settings/api`);
      await expect(page.getByTestId("api-management-panel")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("open-webhooks-panel-btn").click();
      await expect(page.getByTestId("webhooks-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("webhook-spec-guide")).toBeVisible();

      // 3. Create outbound Webhook subscription -> assert one-time secret -> reload -> assert zero secret echo
      await page.getByTestId("webhook-name-input").fill(`RunnerHook-${suf}`);
      await page.getByTestId("webhook-url-input").fill("http://127.0.0.1:19876/unreachable");
      await page.getByTestId("webhook-allow-private").check();
      await page.getByTestId("webhook-timeout-input").fill("800");
      await page.getByTestId("webhook-max-retries-input").fill("2");

      const createWhP = page.waitForResponse(
        (r) => r.url().endsWith("/api/v1/webhooks") && r.request().method() === "POST",
      );
      await page.getByTestId("webhook-create-btn").click();
      const createWhResp = await createWhP;
      expect(createWhResp.status(), await createWhResp.text()).toBe(201);
      const createWhJson = (await createWhResp.json()) as {
        signing_secret_once: string;
        webhook?: { webhook_uid: string };
        subscription?: { webhook_uid: string };
        webhook_uid?: string;
      };
      const webhookUid =
        createWhJson.webhook?.webhook_uid ??
        createWhJson.subscription?.webhook_uid ??
        createWhJson.webhook_uid ??
        "";
      const outboundSecretOnce = createWhJson.signing_secret_once;
      expect(webhookUid).toBeTruthy();
      expect(outboundSecretOnce.startsWith("whsec_")).toBe(true);

      await expect(page.getByTestId("webhook-secret-once")).toBeVisible();
      await expect(page.getByTestId("webhook-secret-once-value")).toContainText(outboundSecretOnce);

      // Reload -> verify raw secret is NOT echoed anywhere
      await page.reload();
      await expect(page.getByTestId("api-management-panel")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("open-webhooks-panel-btn").click();
      await expect(page.getByTestId(`webhook-row-${webhookUid}`)).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("webhook-secret-once")).toHaveCount(0);
      expect(await page.content()).not.toContain(outboundSecretOnce);

      // 4. Trigger Test Dispatch -> delivery row appears in deliveries table -> click Manual Resend
      const testDispP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/webhooks/${webhookUid}/test-dispatch`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`webhook-test-${webhookUid}`).click();
      const testDispResp = await testDispP;
      expect(testDispResp.status(), await testDispResp.text()).toBe(200);
      const testDispBody = (await testDispResp.json()) as {
        delivery?: { delivery_uid: string };
        delivery_uid?: string;
      };
      const deliveryUid = testDispBody.delivery?.delivery_uid ?? testDispBody.delivery_uid ?? "";
      expect(deliveryUid).toBeTruthy();

      await expect(page.getByTestId("webhook-deliveries-table")).toBeVisible();
      await expect(page.getByTestId(`webhook-delivery-row-${deliveryUid}`)).toBeVisible();
      await expect(page.getByTestId(`webhook-resend-${deliveryUid}`)).toBeVisible();

      const resendP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/webhooks/deliveries/${deliveryUid}/resend`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`webhook-resend-${deliveryUid}`).click();
      expect((await resendP).status()).toBe(200);

      // 5. Create Inbound Webhook Source -> send signed POST + duplicate POST -> assert registered ONCE
      await page.getByTestId("inbound-project-select").selectOption(projectUid);
      await page.getByTestId("inbound-name-input").fill(`CiInbound-${suf}`);

      const createInbP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/inbound-webhooks`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("inbound-create-btn").click();
      const createInbResp = await createInbP;
      expect(createInbResp.status(), await createInbResp.text()).toBe(201);
      const createInbJson = (await createInbResp.json()) as {
        signing_secret_once: string;
        source?: { source_uid: string };
        source_uid?: string;
      };
      const sourceUid = createInbJson.source?.source_uid ?? createInbJson.source_uid ?? "";
      const inboundSecretOnce = createInbJson.signing_secret_once;
      expect(sourceUid).toBeTruthy();
      expect(inboundSecretOnce.startsWith("whsec_")).toBe(true);

      await expect(page.getByTestId("webhook-secret-once")).toBeVisible();
      await expect(page.getByTestId("inbound-source-url-once")).toContainText(
        `/api/v1/webhooks/inbound/${sourceUid}`,
      );

      // Send real signed inbound event + duplicate replay
      const extEventId = `ext_e2e_${suf}`;
      const tsSecs = Math.floor(Date.now() / 1000);
      const rawBody = JSON.stringify({
        event_type: "ci.build_completed",
        build_id: `bld-${suf}`,
        status: "passed",
      });
      const sigHeader = signWebhookPayload(inboundSecretOnce, tsSecs, extEventId, rawBody);
      const inboundHeaders = {
        "Content-Type": "application/json",
        "X-Nookrel-Event-Id": extEventId,
        "X-Nookrel-Timestamp": String(tsSecs),
        "X-Nookrel-Signature": sigHeader,
      };

      const firstInb = await page.request.post(`${BASE}/api/v1/webhooks/inbound/${sourceUid}`, {
        data: rawBody,
        headers: inboundHeaders,
      });
      expect([200, 201]).toContain(firstInb.status());

      const dupInb = await page.request.post(`${BASE}/api/v1/webhooks/inbound/${sourceUid}`, {
        data: rawBody,
        headers: inboundHeaders,
      });
      expect(dupInb.status(), await dupInb.text()).toBe(200);
      const dupJson = (await dupInb.json()) as { deduplicated?: boolean };
      expect(dupJson.deduplicated).toBe(true);

      // Reload UI, select project -> verify event appears ONCE and inbound secret is NOT echoed
      await page.reload();
      await expect(page.getByTestId("api-management-panel")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("open-webhooks-panel-btn").click();
      await expect(page.getByTestId("inbound-webhooks-panel")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("inbound-project-select").selectOption(projectUid);
      await expect(page.getByTestId("inbound-events-table")).toBeVisible({ timeout: 10000 });
      await expect(
        page.getByTestId("inbound-events-table").locator("tbody tr", { hasText: extEventId }),
      ).toHaveCount(1);
      expect(await page.content()).not.toContain(inboundSecretOnce);

      // 6. Bilingual zh-CN -> en + desktop & 390x844 mobile axe-core 0 violations
      await runAxe(page);

      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();
      await expect(page.getByTestId("webhook-spec-guide")).toContainText("Headers & Signing");
      await expect(page.getByTestId("webhook-spec-guide")).toContainText("±300s");
      await runAxe(page);

      await page.setViewportSize({ width: 390, height: 844 });
      await expect(page.getByTestId("webhooks-panel")).toBeVisible();
      await runAxe(page);
    } finally {
      await ctx.close();
    }
  });
});

import { expect, test } from "./support/v030";
import fs from "node:fs";
import http from "node:http";
import type { AddressInfo } from "node:net";
import os from "node:os";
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

interface MockServerHandle {
  host: string;
  port: number;
  getHitCount: () => number;
  close: () => Promise<void>;
}

function detectReachableHost(): string {
  const baseHost = new URL(BASE).hostname;
  if (baseHost === "127.0.0.1" || baseHost === "localhost") {
    return "127.0.0.1";
  }
  const ifaces = os.networkInterfaces();
  for (const list of Object.values(ifaces)) {
    for (const info of list ?? []) {
      if (info.family === "IPv4" && !info.internal) {
        return info.address;
      }
    }
  }
  return "127.0.0.1";
}

async function startMockOpenAiServer(): Promise<MockServerHandle> {
  let hits = 0;

  const server = http.createServer((req, res) => {
    hits += 1;
    const chunks: Buffer[] = [];
    req.on("data", (chunk: Buffer) => chunks.push(chunk));
    req.on("end", () => {
      const url = req.url ?? "";
      const rawBody = Buffer.concat(chunks).toString("utf8");
      let parsed: Record<string, unknown> = {};
      if (rawBody.trim()) {
        try {
          parsed = JSON.parse(rawBody) as Record<string, unknown>;
        } catch {
          parsed = {};
        }
      }

      if (url.endsWith("/models") && req.method === "GET") {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            object: "list",
            data: [{ id: "mock-gpt-111", object: "model" }],
          }),
        );
        return;
      }

      if (url.endsWith("/embeddings") && req.method === "POST") {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            object: "list",
            data: [{ object: "embedding", index: 0, embedding: [0.01, 0.02, 0.03] }],
            model: "mock-gpt-111",
            usage: { prompt_tokens: 2, total_tokens: 2 },
          }),
        );
        return;
      }

      if (url.endsWith("/chat/completions") && req.method === "POST") {
        // Deliberately reject tool-calling so probe reports tools: false -> text_assist_only: true
        if (parsed.tools !== undefined) {
          res.writeHead(400, { "Content-Type": "application/json" });
          res.end(
            JSON.stringify({
              error: {
                message: "tools parameter is not supported by this model",
                type: "invalid_request_error",
              },
            }),
          );
          return;
        }

        if (parsed.stream === true) {
          res.writeHead(200, {
            "Content-Type": "text/event-stream",
            "Cache-Control": "no-cache",
            Connection: "keep-alive",
          });
          res.write(
            'data: {"id":"chatcmpl-111","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":"ok"},"finish_reason":null}]}\n\n',
          );
          res.write(
            'data: {"id":"chatcmpl-111","object":"chat.completion.chunk","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}\n\n',
          );
          res.write("data: [DONE]\n\n");
          res.end();
          return;
        }

        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            id: "chatcmpl-111",
            object: "chat.completion",
            choices: [
              {
                index: 0,
                message: { role: "assistant", content: '{"ok":true}' },
                finish_reason: "stop",
              },
            ],
            usage: { prompt_tokens: 4, completion_tokens: 3, total_tokens: 7 },
          }),
        );
        return;
      }

      res.writeHead(404, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ error: { message: "not found" } }));
    });
  });

  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "0.0.0.0", () => resolve());
  });

  const addr = server.address() as AddressInfo;
  return {
    host: detectReachableHost(),
    port: addr.port,
    getHitCount: () => hits,
    close: () =>
      new Promise<void>((resolve) => {
        server.close(() => resolve());
      }),
  };
}

test.describe("T111 Connection Test, 5-Capability Probe & Zero-Model-Call on Locale Switch", () => {
  test("runs synthetic connection test, 5-capability probe with text-assist-only badge, zero AI calls on locale switch, and axe 0 violations", async ({
    browser,
  }) => {
    const mock = await startMockOpenAiServer();
    const origin = new URL(BASE).origin;
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const page = await ctx.newPage();

    try {
      const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        await page.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T111 Team",
            admin_username: "admin111",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
      }

      let loggedIn = false;
      for (const candidate of ["admin111", "admin110", "admin106", "admin114", "admin118", "admin"]) {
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

      const statusAfterLogin = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
      const csrfToken = String(statusAfterLogin.csrf_token ?? "");

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers: { origin, "X-CSRF-Token": csrfToken },
      });

      // 1. Navigate to /settings/models
      await page.goto(`${BASE}/settings/models`);
      await expect(page.getByTestId("ai-models-panel")).toBeVisible({ timeout: 15000 });

      // 2. Expand outbound targets panel and approve target pointing to the local mock OpenAI server
      await page.getByTestId("outbound-targets-toggle").click();
      await page.getByTestId("target-host-input").fill(mock.host);
      await page.getByTestId("target-port-input").fill(String(mock.port));
      await page.getByTestId("target-allow-http").check();
      await page.getByTestId("target-allow-private").check();
      const targetRespP = page.waitForResponse(
        (r) => r.url().includes("/api/v1/ai/outbound-targets") && r.request().method() === "POST",
      );
      await page.getByTestId("target-add-btn").click();
      const targetResp = await targetRespP;
      expect(targetResp.status(), await targetResp.text()).toBe(201);
      await expect(page.getByTestId("outbound-targets-list")).toContainText(`${mock.host}:${mock.port}`);

      // 3. Create model endpoint targeting the mock server
      await page.getByTestId("model-name-input").fill("探测测试模型111");
      await page.getByTestId("model-adapter-select").selectOption("openai_compatible");
      await page.getByTestId("model-base-url-input").fill(`http://${mock.host}:${mock.port}/v1`);
      await page.getByTestId("model-id-input").fill("mock-gpt-111");
      await page.getByTestId("model-api-key-input").fill("sk-nookrel-t111-mock-key-001");

      const createModelRespP = page.waitForResponse(
        (r) => r.url().endsWith("/api/v1/ai/models") && r.request().method() === "POST",
      );
      await page.getByTestId("model-create-submit").click();
      const createModelResp = await createModelRespP;
      expect(createModelResp.status(), await createModelResp.text()).toBe(201);
      const createdBody = (await createModelResp.json()) as {
        model: { model_uid: string };
      };
      const modelUid = createdBody.model.model_uid;
      await expect(page.getByTestId(`model-row-${modelUid}`)).toBeVisible();

      // 4. Click "Test Connection" and verify success + synthetic-only feedback
      const testRespP = page.waitForResponse(
        (r) =>
          r.url().includes(`/api/v1/ai/models/${modelUid}/test-connection`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`model-test-${modelUid}`).click();
      const testResp = await testRespP;
      expect(testResp.status(), await testResp.text()).toBe(200);
      const testJson = (await testResp.json()) as {
        result: { ok: boolean; synthetic_only: boolean; latency_ms: number };
      };
      expect(testJson.result.ok).toBe(true);
      expect(testJson.result.synthetic_only).toBe(true);

      const testResultBanner = page.getByTestId(`model-test-result-${modelUid}`);
      await expect(testResultBanner).toBeVisible();
      await expect(testResultBanner).toContainText("连接测试通过");
      await expect(testResultBanner).toContainText("仅合成探针");

      // 5. Click "Probe Capabilities" and verify all 5 capability badges + text_assist_only badge
      const probeRespP = page.waitForResponse(
        (r) =>
          r.url().includes(`/api/v1/ai/models/${modelUid}/probe`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`model-probe-${modelUid}`).click();
      const probeResp = await probeRespP;
      expect(probeResp.status(), await probeResp.text()).toBe(200);
      const probeJson = (await probeResp.json()) as {
        capabilities: {
          streaming: boolean;
          structured_output: boolean;
          tools: boolean;
          vision: boolean;
          embedding: boolean;
          text_assist_only: boolean;
        };
      };
      expect(probeJson.capabilities.streaming).toBe(true);
      expect(probeJson.capabilities.structured_output).toBe(true);
      expect(probeJson.capabilities.tools).toBe(false);
      expect(probeJson.capabilities.vision).toBe(true);
      expect(probeJson.capabilities.embedding).toBe(true);
      expect(probeJson.capabilities.text_assist_only).toBe(true);

      await expect(page.getByTestId(`model-cap-streaming-${modelUid}`)).toHaveAttribute(
        "data-supported",
        "true",
      );
      await expect(page.getByTestId(`model-cap-structured_output-${modelUid}`)).toHaveAttribute(
        "data-supported",
        "true",
      );
      await expect(page.getByTestId(`model-cap-tools-${modelUid}`)).toHaveAttribute(
        "data-supported",
        "false",
      );
      await expect(page.getByTestId(`model-cap-vision-${modelUid}`)).toHaveAttribute(
        "data-supported",
        "true",
      );
      await expect(page.getByTestId(`model-cap-embedding-${modelUid}`)).toHaveAttribute(
        "data-supported",
        "true",
      );
      await expect(page.getByTestId(`model-text-only-${modelUid}`)).toBeVisible();
      await expect(page.getByTestId(`model-text-only-${modelUid}`)).toContainText("仅文本辅助模式");

      // 6. Run axe-core in zh-CN
      await runAxe(page);

      // 7. Track all /api/v1/ai/ requests and mock server hits while switching zh-CN -> en -> zh-CN
      const aiRequestsDuringLocaleSwitch: string[] = [];
      const onRequest = (req: import("@playwright/test").Request) => {
        if (req.url().includes("/api/v1/ai/")) {
          aiRequestsDuringLocaleSwitch.push(`${req.method()} ${req.url()}`);
        }
      };
      const hitsBeforeSwitch = mock.getHitCount();
      page.on("request", onRequest);

      // Switch zh-CN -> en
      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();

      await expect(page.getByTestId(`model-test-${modelUid}`)).toHaveText("Test connection");
      await expect(page.getByTestId(`model-probe-${modelUid}`)).toHaveText("Probe capabilities");
      await expect(page.getByTestId(`model-text-only-${modelUid}`)).toContainText(
        "Text-assist only",
      );

      // Run axe-core in en
      await runAxe(page);

      // Switch en -> zh-CN
      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "简体中文" }).click();
      await page.getByTestId("tool-avatar").click();

      await expect(page.getByTestId(`model-test-${modelUid}`)).toHaveText("测试连接");
      await expect(page.getByTestId(`model-probe-${modelUid}`)).toHaveText("探测能力");
      await expect(page.getByTestId(`model-text-only-${modelUid}`)).toContainText("仅文本辅助模式");

      page.off("request", onRequest);

      // Assert zero AI backend calls and zero upstream model calls during locale switching
      expect(aiRequestsDuringLocaleSwitch).toEqual([]);
      expect(mock.getHitCount()).toBe(hitsBeforeSwitch);
    } finally {
      await ctx.close();
      await mock.close();
    }
  });
});

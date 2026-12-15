import { expect, test } from "@playwright/test";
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
  getChatHits: () => number;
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
  let chatHits = 0;

  const server = http.createServer((req, res) => {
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
            data: [{ id: "mock-gpt-114", object: "model" }],
          }),
        );
        return;
      }

      if (url.endsWith("/chat/completions") && req.method === "POST") {
        chatHits += 1;
        const replyText =
          chatHits === 1
            ? "T114 mock assistant reply: document summary ready."
            : `T114 mock continued reply #${chatHits}: additional details.`;

        if (parsed.stream === true) {
          res.writeHead(200, {
            "Content-Type": "text/event-stream",
            "Cache-Control": "no-cache",
            Connection: "keep-alive",
          });
          res.write(
            `data: ${JSON.stringify({
              id: `chatcmpl-114-${chatHits}`,
              object: "chat.completion.chunk",
              choices: [{ index: 0, delta: { content: replyText }, finish_reason: null }],
            })}\n\n`,
          );
          res.write(
            `data: ${JSON.stringify({
              id: `chatcmpl-114-${chatHits}`,
              object: "chat.completion.chunk",
              choices: [{ index: 0, delta: {}, finish_reason: "stop" }],
            })}\n\n`,
          );
          res.write("data: [DONE]\n\n");
          res.end();
          return;
        }

        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            id: `chatcmpl-114-${chatHits}`,
            object: "chat.completion",
            choices: [
              {
                index: 0,
                message: { role: "assistant", content: replyText },
                finish_reason: "stop",
              },
            ],
            usage: { prompt_tokens: 12, completion_tokens: 10, total_tokens: 22 },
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
    getChatHits: () => chatHits,
    close: () =>
      new Promise<void>((resolve) => {
        server.close(() => resolve());
      }),
  };
}

test.describe("T114 Collapsible AI Sidebar, Pre-Call Disclosure, References, Mine Resume & Narrow Fullscreen", () => {
  test("verifies AI sidebar workflow, disclosure, copy/continue, scroll preservation, Mine resume, narrow fullscreen, zero AI calls on locale switch & axe 0 violations", async ({
    browser,
  }) => {
    const mock = await startMockOpenAiServer();
    const origin = new URL(BASE).origin;
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const page = await ctx.newPage();

    try {
      // 1. Bootstrap admin, login, set locale to zh-CN
      const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        await page.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T114 Team",
            admin_username: "admin114",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
      }

      let loggedIn = false;
      for (const candidate of ["admin114", "admin111", "admin110", "admin106", "admin118", "admin"]) {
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
      const headers = { origin, "X-CSRF-Token": csrfToken };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers,
      });

      // Approve outbound target, create model, and set global chat route
      const targetRes = await page.request.post(`${BASE}/api/v1/ai/outbound-targets`, {
        data: {
          host: mock.host,
          port: mock.port,
          allow_http: true,
          allow_private_ip: true,
        },
        headers,
      });
      expect([200, 201, 409]).toContain(targetRes.status());

      const modelRes = await page.request.post(`${BASE}/api/v1/ai/models`, {
        data: {
          name: "T114对话模型",
          adapter_kind: "openai_compatible",
          base_url: `http://${mock.host}:${mock.port}/v1`,
          model_id: "mock-gpt-114",
          api_key: "sk-nookrel-t114-mock-key-001",
          context_window_tokens: 32768,
          timeout_ms: 30000,
          is_default: true,
          daily_token_limit: 0,
          monthly_token_limit: 0,
          allowed_member_mode: "all",
          allowed_member_uids: [],
        },
        headers,
      });
      expect(modelRes.status(), await modelRes.text()).toBe(201);
      const modelUid = ((await modelRes.json()) as { model: { model_uid: string } }).model.model_uid;

      const routeRes = await page.request.put(`${BASE}/api/v1/ai/routing`, {
        data: {
          scope_type: "global",
          project_uid: "",
          purpose: "chat",
          model_uid: modelUid,
        },
        headers,
      });
      expect(routeRes.status(), await routeRes.text()).toBe(200);

      // Create a project + document
      const suf = Date.now().toString().slice(-5);
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: { name: `AIProj-${suf}`, description: "T114 AI sidebar project", timezone: "Asia/Shanghai" },
        headers,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = ((await projRes.json()) as { project: { project_uid: string } }).project.project_uid;

      const docRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/docs`, {
        data: {
          title: "T114 需求说明文档",
          blocks: [
            {
              block_type: "paragraph",
              attrs: {},
              content: [{ type: "text", text: "这是一份用于 AI 侧栏引用的项目文档。" }],
            },
          ],
        },
        headers,
      });
      expect(docRes.status(), await docRes.text()).toBe(201);
      const docUid = ((await docRes.json()) as { document: { doc_uid: string } }).document.doc_uid;

      // 2. Open project page, note current URL & scroll position, open AI sidebar
      await page.goto(`${BASE}/projects/${projectUid}`);
      await expect(page.getByTestId("topbar-ai-btn")).toBeVisible({ timeout: 15000 });
      const urlBeforeAi = page.url();
      const scrollBeforeAi = await page.evaluate(() => window.scrollY);

      await page.getByTestId("topbar-ai-btn").click();
      await expect(page.getByTestId("ai-sidebar")).toBeVisible({ timeout: 15000 });

      // Create new session
      const createSessP = page.waitForResponse(
        (r) => r.url().endsWith("/api/v1/ai/sessions") && r.request().method() === "POST",
      );
      await page.getByTestId("ai-new-session-btn").click();
      const createSessResp = await createSessP;
      expect(createSessResp.status(), await createSessResp.text()).toBe(201);
      const sessionUid = (
        (await createSessResp.json()) as { session: { session_uid: string } }
      ).session.session_uid;

      // Attach doc reference and verify disclosure bar updates with recipient/purpose/project/model/source version
      await page.getByTestId("ai-ref-type-select").selectOption("doc");
      await page.getByTestId("ai-ref-uid-input").fill(docUid);
      const patchRefP = page.waitForResponse(
        (r) =>
          r.url().includes(`/api/v1/ai/sessions/${sessionUid}`) &&
          r.request().method() === "PATCH",
      );
      await page.getByTestId("ai-add-ref-btn").click();
      const patchRefResp = await patchRefP;
      expect(patchRefResp.status(), await patchRefResp.text()).toBe(200);

      const disclosureBar = page.getByTestId("ai-disclosure-bar");
      await expect(disclosureBar).toBeVisible();
      await expect(page.getByTestId("ai-disclosure-recipient")).toContainText(mock.host);
      await expect(page.getByTestId("ai-disclosure-purpose")).toContainText("chat");
      await expect(page.getByTestId("ai-disclosure-project")).toContainText(projectUid);
      await expect(page.getByTestId("ai-disclosure-model")).toContainText("T114对话模型");
      await expect(page.getByTestId("ai-disclosure-refs")).toContainText(docUid);

      // Save private draft, then send prompt
      await page.getByTestId("ai-prompt-input").fill("请总结这份文档的核心要点");
      await page.getByTestId("ai-save-draft-btn").click();
      await expect(page.getByTestId("ai-status-notice")).toBeVisible();

      const sendMsgP = page.waitForResponse(
        (r) =>
          r.url().includes(`/api/v1/ai/sessions/${sessionUid}/messages`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("ai-send-btn").click();
      const sendMsgResp = await sendMsgP;
      expect(sendMsgResp.status(), await sendMsgResp.text()).toBe(200);

      await expect(page.getByTestId("ai-message-list")).toContainText(
        "T114 mock assistant reply: document summary ready.",
      );

      // Test Copy & Continue
      await page.getByTestId("ai-copy-btn").click();
      await expect(page.getByTestId("ai-copy-status")).toBeVisible();

      const contP = page.waitForResponse(
        (r) =>
          r.url().includes(`/api/v1/ai/sessions/${sessionUid}/continue`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("ai-continue-btn").click();
      const contResp = await contP;
      expect(contResp.status(), await contResp.text()).toBe(200);
      await expect(page.getByTestId("ai-message-list")).toContainText(
        "T114 mock continued reply #2: additional details.",
      );

      // Run axe-core in zh-CN with sidebar open
      await runAxe(page);

      // 3. Close AI sidebar -> assert current URL & scroll position unchanged
      await page.getByTestId("ai-close-btn").click();
      await expect(page.getByTestId("ai-sidebar")).toHaveCount(0);
      expect(page.url()).toBe(urlBeforeAi);
      const scrollAfterAi = await page.evaluate(() => window.scrollY);
      expect(scrollAfterAi).toBe(scrollBeforeAi);

      // 4. Navigate to /mine ("我自己"), verify private AI session is listed and Resume opens sidebar with history
      await page.goto(`${BASE}/mine`);
      await expect(page.getByTestId("mine-ai-sessions")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId(`mine-ai-session-${sessionUid}`)).toBeVisible();
      await page.getByTestId(`mine-ai-resume-${sessionUid}`).click();
      await expect(page.getByTestId("ai-sidebar")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("ai-message-list")).toContainText(
        "T114 mock assistant reply: document summary ready.",
      );

      // 6. Switch language zh-CN -> en -> assert 0 /api/v1/ai/sessions/.*/messages requests triggered
      const messageCallsDuringLocaleSwitch: string[] = [];
      const onRequest = (req: import("@playwright/test").Request) => {
        if (/\/api\/v1\/ai\/sessions\/[^/]+\/messages/.test(req.url())) {
          messageCallsDuringLocaleSwitch.push(`${req.method()} ${req.url()}`);
        }
      };
      const chatHitsBeforeSwitch = mock.getChatHits();
      page.on("request", onRequest);

      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();

      await expect(page.getByTestId("ai-new-session-btn")).toHaveText("New session");
      await expect(page.getByTestId("ai-send-btn")).toHaveText("Send");
      expect(messageCallsDuringLocaleSwitch).toEqual([]);
      expect(mock.getChatHits()).toBe(chatHitsBeforeSwitch);

      page.off("request", onRequest);

      // Run axe-core in en with sidebar open
      await runAxe(page);

      // 5. Resize viewport to narrow mobile (375x812), open AI sidebar -> verify fullscreen panel visible & accessible
      await page.getByTestId("ai-close-btn").click();
      await page.setViewportSize({ width: 375, height: 812 });
      await page.getByTestId("topbar-ai-btn").click();
      await expect(page.getByTestId("ai-sidebar")).toBeVisible();
      const mobileBox = await page.getByTestId("ai-sidebar").boundingBox();
      expect(mobileBox).not.toBeNull();
      expect(mobileBox!.width).toBeGreaterThanOrEqual(365);
      await runAxe(page);
    } finally {
      await ctx.close();
      await mock.close();
    }
  });
});

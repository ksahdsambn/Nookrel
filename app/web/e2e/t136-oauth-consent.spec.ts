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

function generatePkce(): { verifier: string; challenge: string } {
  const verifier = crypto.randomBytes(32).toString("base64url");
  const challenge = crypto.createHash("sha256").update(verifier).digest("base64url");
  return { verifier, challenge };
}

test.describe("T136 OAuth 2.1 + PKCE Bilingual Consent View, Focus/Route Preservation & End-to-End Token Exchange", () => {
  test("verifies unauthenticated redirect preservation, instant zh-CN/en switch with zero early submit, narrow-screen & desktop axe 0 violations, Deny error=access_denied, Approve code exchange & live /mcp call", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const adminCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const adminPage = await adminCtx.newPage();
    const page = await ctx.newPage();

    try {
      // 1. Bootstrap admin and provision an isolated human user, project, MCP Agent & OAuth client
      const st0 = await (await adminPage.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        await adminPage.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T136 Team",
            admin_username: "admin",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
      }

      let loggedIn = false;
      for (const candidate of ["admin", "admin136", "admin128", "admin118"]) {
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

      const adminStatus = (await (
        await adminPage.request.get(`${BASE}/api/v1/auth/status`)
      ).json()) as {
        csrf_token?: string;
        user?: { user_uid?: string };
      };
      const adminHeaders = { origin, "X-CSRF-Token": String(adminStatus.csrf_token ?? "") };

      const suf = Date.now().toString().slice(-6);
      const specUser = `e2e136_${suf}`;
      const createUserRes = await adminPage.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: { username: specUser, password: "SpecPassword123!" },
        headers: adminHeaders,
      });
      expect(createUserRes.status(), await createUserRes.text()).toBe(201);
      const createdUserBody = (await createUserRes.json()) as {
        user_uid?: string;
        user?: { user_uid?: string };
      };
      const specUserUid = createdUserBody.user_uid ?? createdUserBody.user?.user_uid ?? "";
      expect(specUserUid).toBeTruthy();

      // Clear must_change_password via a throwaway context so `page` remains unauthenticated for step 2
      const tempCtx = await browser.newContext();
      const tempPage = await tempCtx.newPage();
      try {
        const uLogin = await tempPage.request.post(`${BASE}/api/v1/auth/login`, {
          data: { identifier: specUser, password: "SpecPassword123!" },
          headers: { origin },
        });
        expect(uLogin.status(), await uLogin.text()).toBe(200);
        const uStatus = (await (
          await tempPage.request.get(`${BASE}/api/v1/auth/status`)
        ).json()) as { csrf_token?: string };
        const pwRes = await tempPage.request.post(`${BASE}/api/v1/auth/password/change`, {
          data: {
            current_password: "SpecPassword123!",
            new_password: "SpecPassword456!",
          },
          headers: { origin, "X-CSRF-Token": String(uStatus.csrf_token ?? "") },
        });
        expect(pwRes.status(), await pwRes.text()).toBe(200);
      } finally {
        await tempCtx.close();
      }

      // Create project, add specUser + MCP-enabled Agent
      const projRes = await adminPage.request.post(`${BASE}/api/v1/projects`, {
        data: {
          name: `T136OAuthProj-${suf}`,
          description: "T136 OAuth 2.1 consent verification project",
          timezone: "Asia/Shanghai",
        },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = (
        (await projRes.json()) as { project: { project_uid: string } }
      ).project.project_uid;

      const addHumanRes = await adminPage.request.post(
        `${BASE}/api/v1/projects/${projectUid}/members`,
        {
          data: { subject_uid: specUserUid, subject_kind: "human", role: "project_admin" },
          headers: adminHeaders,
        },
      );
      expect(addHumanRes.status(), await addHumanRes.text()).toBe(200);

      const agentRes = await adminPage.request.post(`${BASE}/api/v1/agents`, {
        data: {
          display_name: `T136Agent-${suf}`,
          responsibility: "External OAuth 2.1 MCP client agent",
          owner_user_uid: specUserUid,
          rest_enabled: true,
          mcp_enabled: true,
        },
        headers: adminHeaders,
      });
      expect(agentRes.status(), await agentRes.text()).toBe(201);
      const agentBody = (await agentRes.json()) as {
        agent_uid?: string;
        agent?: { agent_uid?: string };
      };
      const agentUid = agentBody.agent_uid ?? agentBody.agent?.agent_uid ?? "";
      expect(agentUid).toBeTruthy();

      const addAgentRes = await adminPage.request.post(
        `${BASE}/api/v1/projects/${projectUid}/members`,
        {
          data: { subject_uid: agentUid, subject_kind: "agent", role: "editor" },
          headers: adminHeaders,
        },
      );
      expect(addAgentRes.status(), await addAgentRes.text()).toBe(200);

      // Register OAuth 2.1 dynamic client linked to agentUid
      const redirectUri = "http://127.0.0.1:19999/oauth-cb";
      const regRes = await adminPage.request.post(`${BASE}/oauth/register`, {
        data: {
          client_name: `T136-MCP-Client-${suf}`,
          registration_kind: "dynamic",
          redirect_uris: [redirectUri],
          allowed_scopes: ["mcp:read", "mcp:write"],
          linked_agent_uid: agentUid,
        },
        headers: { origin },
      });
      expect(regRes.status(), await regRes.text()).toBe(201);
      const regBody = (await regRes.json()) as { client_id: string };
      const clientId = regBody.client_id;
      expect(clientId).toBeTruthy();

      // Intercept external loopback callback so Playwright captures the redirect URL cleanly
      await page.route("http://127.0.0.1:19999/oauth-cb*", async (route) => {
        await route.fulfill({
          status: 200,
          contentType: "text/html",
          body: "<!doctype html><html><body><h1 id=\"cb-ok\">OAuth Callback Captured</h1></body></html>",
        });
      });

      const pkce1 = generatePkce();
      const state1 = `st_deny_${suf}`;
      const resourceAudience = `${origin}/mcp`;
      const buildAuthUrl = (state: string, challenge: string) => {
        const sp = new URLSearchParams({
          client_id: clientId,
          redirect_uri: redirectUri,
          response_type: "code",
          scope: "mcp:read mcp:write",
          state,
          code_challenge: challenge,
          code_challenge_method: "S256",
          resource: resourceAudience,
        });
        return `${BASE}/oauth/authorize?${sp.toString()}`;
      };

      const authUrl1 = buildAuthUrl(state1, pkce1.challenge);

      // 2. Unauthenticated visit to /oauth/authorize preserves full query string and prompts login
      await page.goto(authUrl1);
      await expect(page.getByTestId("oauth-login-required")).toBeVisible();
      expect(new URL(page.url()).pathname).toBe("/oauth/authorize");
      expect(new URL(page.url()).searchParams.get("state")).toBe(state1);
      expect(new URL(page.url()).searchParams.get("code_challenge")).toBe(pkce1.challenge);

      // Sign in directly via the login form -> stays on /oauth/authorize with all params intact!
      await page.locator("#nk-login-id").fill(specUser);
      await page.locator("#nk-login-pwd").fill("SpecPassword456!");
      await page.getByTestId("login-form").locator('button[type="submit"]').click();

      await expect(page.getByTestId("oauth-consent-view")).toBeVisible();
      await expect(page.getByTestId("oauth-client-name")).toContainText(`T136-MCP-Client-${suf}`);
      await expect(page.getByTestId("oauth-agent-identity")).toContainText(`T136Agent-${suf}`);
      await expect(page.getByTestId("oauth-resource-audience")).toContainText(resourceAudience);
      await expect(page.getByTestId(`oauth-project-checkbox-${projectUid}`)).toBeChecked();
      await expect(page.getByTestId("oauth-scope-mcp:read")).toBeVisible();
      await expect(page.getByTestId("oauth-scope-mcp:write")).toBeVisible();
      await expect(page.getByTestId("oauth-has-write-badge")).toBeVisible();

      const originalSearch = new URL(page.url()).search;

      // 3. Spy on /api/v1/oauth/authorize/decision: instant zh-CN <-> en toggle MUST NOT submit!
      let decisionCalls = 0;
      page.on("request", (req) => {
        if (req.url().includes("/api/v1/oauth/authorize/decision")) {
          decisionCalls += 1;
        }
      });

      // Ensure starting in zh-CN and run desktop axe
      await page.getByTestId("locale-btn-zh-CN").click();
      await expect(page.getByTestId("oauth-consent-title")).toHaveText("授权外部 MCP 客户端访问");
      expect(decisionCalls).toBe(0);
      await runAxe(page);

      // Switch to English -> instant update, focus preserved, query params preserved, 0 early submits
      const enBtn = page.getByTestId("locale-btn-en");
      await enBtn.click();
      await expect(page.getByTestId("oauth-consent-title")).toHaveText(
        "Authorize External MCP Client",
      );
      await expect(page.getByTestId("oauth-approve-btn")).toHaveText("Approve Access");
      await expect(page.getByTestId("oauth-deny-btn")).toHaveText("Deny Access");
      await expect(enBtn).toBeFocused();
      expect(new URL(page.url()).search).toBe(originalSearch);
      await expect(page.getByTestId(`oauth-project-checkbox-${projectUid}`)).toBeChecked();
      expect(decisionCalls).toBe(0);
      await runAxe(page);

      // Narrow screen (390x844) a11y + usability check
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(page.getByTestId("oauth-approve-btn")).toBeVisible();
      await expect(page.getByTestId("oauth-deny-btn")).toBeVisible();
      await runAxe(page);

      // Switch back to zh-CN at desktop viewport -> still 0 early submits
      await page.setViewportSize({ width: 1280, height: 900 });
      const zhBtn = page.getByTestId("locale-btn-zh-CN");
      await zhBtn.click();
      await expect(page.getByTestId("oauth-consent-title")).toHaveText("授权外部 MCP 客户端访问");
      await expect(zhBtn).toBeFocused();
      expect(new URL(page.url()).search).toBe(originalSearch);
      expect(decisionCalls).toBe(0);

      // 4. Deny flow -> redirects to redirect_uri with error=access_denied & exact state
      await page.getByTestId("oauth-deny-btn").click();
      await page.waitForURL((u) => u.href.startsWith(redirectUri));
      const denyUrl = new URL(page.url());
      expect(denyUrl.searchParams.get("error")).toBe("access_denied");
      expect(denyUrl.searchParams.get("state")).toBe(state1);
      expect(decisionCalls).toBe(1);

      // 5. Approve flow -> redirects to redirect_uri with single-use authorization code & state
      const pkce2 = generatePkce();
      const state2 = `st_ok_${suf}`;
      await page.goto(buildAuthUrl(state2, pkce2.challenge));
      await expect(page.getByTestId("oauth-consent-view")).toBeVisible();
      await page.getByTestId("oauth-approve-btn").click();
      await page.waitForURL((u) => u.href.startsWith(redirectUri));

      const approveUrl = new URL(page.url());
      const authCode = approveUrl.searchParams.get("code") ?? "";
      expect(authCode.startsWith("nko_code_")).toBe(true);
      expect(approveUrl.searchParams.get("state")).toBe(state2);

      // 6. Exchange code + PKCE verifier at POST /oauth/token (form-urlencoded)
      const tokenRes = await page.request.post(`${BASE}/oauth/token`, {
        form: {
          grant_type: "authorization_code",
          client_id: clientId,
          code: authCode,
          redirect_uri: redirectUri,
          code_verifier: pkce2.verifier,
          resource: resourceAudience,
        },
      });
      expect(tokenRes.status(), await tokenRes.text()).toBe(200);
      const tokenBody = (await tokenRes.json()) as {
        access_token: string;
        refresh_token: string;
        token_type: string;
        identity_mode?: string;
        resource?: string;
      };
      expect(tokenBody.access_token.startsWith("nko_at_")).toBe(true);
      expect(tokenBody.refresh_token.startsWith("nko_rt_")).toBe(true);
      expect(tokenBody.token_type).toBe("Bearer");

      // 7. Call live /mcp with the newly issued OAuth 2.1 access token
      const mcpInitRes = await page.request.post(`${BASE}/mcp`, {
        data: {
          jsonrpc: "2.0",
          id: 1,
          method: "initialize",
          params: {
            protocolVersion: "2025-11-25",
            capabilities: {},
            clientInfo: { name: "t136-e2e-oauth", version: "1.0.0" },
          },
        },
        headers: {
          Authorization: `Bearer ${tokenBody.access_token}`,
          Accept: "application/json, text/event-stream",
        },
      });
      expect(mcpInitRes.status(), await mcpInitRes.text()).toBe(200);
    } finally {
      await ctx.close();
      await adminCtx.close();
    }
  });
});

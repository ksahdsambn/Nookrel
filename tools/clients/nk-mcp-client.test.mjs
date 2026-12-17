import assert from "node:assert/strict";
import crypto from "node:crypto";
import http from "node:http";
import test from "node:test";
import {
  assertOutputSecretsRedacted,
  generatePkcePair,
  NookrelMcpClient,
  parseCliArgs,
  parseMcpToolResult,
  parseSseJsonMessages,
  redactSecret,
  signWebhookPayload,
  T137_ALL_TOOL_NAMES,
  T138_ALL_TOOL_NAMES,
  T142_SEVEN_GROUP_PARITY,
  verifyT135,
  verifyT136,
  verifyT137,
  verifyT138,
  verifyT139,
  verifyT140,
  verifyT141,
  verifyT142,
  verifyT143,
  verifyWebhookSignature,
} from "./nk-mcp-client.mjs";

function startMockMcpServer() {
  const validMcpTok = "mcp-valid-placeholder";
  const restTok = "rest-wrong-channel-placeholder";
  const modelKey = "model-wrong-channel-placeholder";
  const revokedTok = "mcp-revoked-placeholder";
  const expiredTok = "mcp-expired-placeholder";

  const sessions = new Set();
  const cancelledIds = new Set();
  let sidSeq = 1;

  const allowedTools = [
    {
      name: "nookrel.diag.progress_probe",
      zh: "只读进度与取消探测工具",
      en: "Read-only progress and cancellation diagnostic probe",
    },
    {
      name: "nookrel.diag.projects_scope",
      zh: "查询授权项目范围",
      en: "Inspect authorized project scope",
    },
    {
      name: "nookrel.diag.tasks_probe",
      zh: "任务只读探测",
      en: "Read-only tasks probe",
    },
  ];

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    const origin = `http://${req.headers.host || "127.0.0.1"}`;
    const locale = req.headers["x-nookrel-locale"] === "en" ? "en" : "zh-CN";

    const sendJson = (status, body, extra = {}) => {
      res.writeHead(status, {
        "Content-Type": "application/json",
        "Content-Language": locale,
        ...extra,
      });
      res.end(JSON.stringify(body));
    };

    if (url.pathname !== "/mcp") {
      sendJson(404, { code: "NOT_FOUND" });
      return;
    }

    const auth = String(req.headers.authorization || "");
    if (!auth.startsWith("Bearer ")) {
      if (String(req.headers.cookie || "").includes("nookrel_session")) {
        sendJson(403, { code: "CHANNEL_MISMATCH", message: "Web cookie not allowed on /mcp" });
        return;
      }
      sendJson(
        401,
        { code: "UNAUTHORIZED", message: "Missing Bearer token" },
        { "WWW-Authenticate": `Bearer resource_metadata="${origin}/.well-known/oauth-protected-resource"` },
      );
      return;
    }

    const tok = auth.slice("Bearer ".length).trim();
    if (tok === restTok || tok === modelKey) {
      sendJson(403, { code: "CHANNEL_MISMATCH", message: "Wrong token channel" });
      return;
    }
    if (tok === revokedTok || tok === expiredTok || tok !== validMcpTok) {
      sendJson(
        401,
        { code: tok === revokedTok ? "TOKEN_REVOKED" : tok === expiredTok ? "TOKEN_EXPIRED" : "UNAUTHORIZED" },
        { "WWW-Authenticate": `Bearer resource_metadata="${origin}/.well-known/oauth-protected-resource"` },
      );
      return;
    }

    const protoHdr = String(req.headers["mcp-protocol-version"] || "");
    const supported = new Set(["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"]);
    if (protoHdr && !supported.has(protoHdr)) {
      sendJson(400, { code: "VALIDATION_ERROR", message: "Unsupported MCP-Protocol-Version" });
      return;
    }

    if (req.method === "DELETE") {
      const sid = String(req.headers["mcp-session-id"] || "");
      sessions.delete(sid);
      res.writeHead(204);
      res.end();
      return;
    }

    if (req.method !== "POST") {
      sendJson(405, { code: "METHOD_NOT_ALLOWED" });
      return;
    }

    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", async () => {
      const msg = JSON.parse(raw || "{}");
      if (msg.method === "initialize") {
        const sid = `mcps_${sidSeq++}`;
        sessions.add(sid);
        sendJson(
          200,
          {
            jsonrpc: "2.0",
            id: msg.id,
            result: {
              protocolVersion: "2025-11-25",
              capabilities: { tools: {} },
              serverInfo: { name: "nookrel-mcp", version: "1.0.0" },
            },
          },
          { "Mcp-Session-Id": sid, "MCP-Protocol-Version": "2025-11-25" },
        );
        return;
      }

      if (msg.method === "notifications/initialized") {
        res.writeHead(202);
        res.end();
        return;
      }

      if (msg.method === "notifications/cancelled") {
        cancelledIds.add(String(msg.params?.requestId));
        res.writeHead(202);
        res.end();
        return;
      }

      if (msg.method === "tools/list") {
        const limit = Number(msg.params?.limit ?? 20);
        const cur = msg.params?.cursor ? Number(String(msg.params.cursor).replace("cur_", "")) : 0;
        const mapped = allowedTools.map((t) => ({
          name: t.name,
          description: locale === "en" ? t.en : t.zh,
          inputSchema: { type: "object", properties: {} },
        }));
        const slice = mapped.slice(cur, cur + limit);
        const nextCur = cur + slice.length < mapped.length ? `cur_${cur + slice.length}` : undefined;
        sendJson(200, {
          jsonrpc: "2.0",
          id: msg.id,
          result: nextCur ? { tools: slice, nextCursor: nextCur } : { tools: slice },
        });
        return;
      }

      if (msg.method === "tools/call") {
        const name = msg.params?.name;
        if (!allowedTools.some((t) => t.name === name)) {
          sendJson(200, {
            jsonrpc: "2.0",
            id: msg.id,
            result: { isError: true, content: [{ type: "text", text: JSON.stringify({ code: "FORBIDDEN" }) }] },
          });
          return;
        }
        const steps = Number(msg.params?.arguments?.steps ?? 3);
        const delayMs = Number(msg.params?.arguments?.step_delay_ms ?? 10);
        const progTok = msg.params?._meta?.progressToken;

        res.writeHead(200, {
          "Content-Type": "text/event-stream",
          "Cache-Control": "no-cache",
        });

        let completed = 0;
        let wasCancelled = false;
        for (let i = 1; i <= steps; i += 1) {
          if (cancelledIds.has(String(msg.id))) {
            wasCancelled = true;
            break;
          }
          if (delayMs > 0) await new Promise((r) => setTimeout(r, delayMs));
          if (cancelledIds.has(String(msg.id))) {
            wasCancelled = true;
            break;
          }
          completed = i;
          if (progTok) {
            const notif = {
              jsonrpc: "2.0",
              method: "notifications/progress",
              params: { progressToken: progTok, progress: i, total: steps },
            };
            res.write(`event: message\ndata: ${JSON.stringify(notif)}\n\n`);
          }
        }

        const finalResp = {
          jsonrpc: "2.0",
          id: msg.id,
          result: {
            isError: wasCancelled,
            content: [
              {
                type: "text",
                text: JSON.stringify({
                  status: wasCancelled ? "cancelled" : "completed",
                  completed_steps: completed,
                }),
              },
            ],
          },
        };
        res.write(`event: message\ndata: ${JSON.stringify(finalResp)}\n\n`);
        res.end();
        return;
      }

      sendJson(400, { code: "UNKNOWN_METHOD" });
    });
  });

  const FETCH_BAD_PORTS = new Set([1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6697, 10080]);
  return new Promise((resolve) => {
    const tryListen = () => {
      server.listen(0, "127.0.0.1", () => {
        const addr = server.address();
        if (FETCH_BAD_PORTS.has(addr.port)) {
          server.close(() => tryListen());
          return;
        }
        resolve({
          server,
          baseUrl: `http://127.0.0.1:${addr.port}`,
          tokens: { validMcpTok, restTok, modelKey, revokedTok, expiredTok },
        });
      });
    };
    tryListen();
  });
}

test("nk-mcp-client verifies full T135 Remote MCP Streamable HTTP contract cleanly", async () => {
  assert.equal(redactSecret("mcp_secret_token"), "mcp_***en");
  const parsed = parseSseJsonMessages('event: message\ndata: {"jsonrpc":"2.0","id":1,"result":{}}\n\n');
  assert.equal(parsed.length, 1);

  const { server, baseUrl, tokens } = await startMockMcpServer();
  try {
    const summary = await verifyT135({
      baseUrl,
      token: tokens.validMcpTok,
      restToken: tokens.restTok,
      modelKey: tokens.modelKey,
      revokedToken: tokens.revokedTok,
      expiredToken: tokens.expiredTok,
      hiddenTool: "nookrel.diag.workbooks_probe",
    });
    assert.equal(summary.ok, true);
    assert.equal(summary.negotiated_protocol_version, "2025-11-25");
    assert.ok(summary.total_checks >= 20);

    const adhoc = new NookrelMcpClient({ baseUrl, token: tokens.validMcpTok, locale: "en" });
    const init = await adhoc.initialize("2025-11-25");
    assert.equal(init.status, 200);
    await adhoc.disconnect();
  } finally {
    await new Promise((r) => server.close(r));
  }
});

function startMockOAuthMcpServer() {
  const clients = new Map();
  const codes = new Map();
  const delegations = new Map();
  const tokens = new Map();
  let seq = 1;

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    const origin = `http://${req.headers.host || "127.0.0.1"}`;
    const expectedResource = `${origin}/mcp`;

    const sendJson = (status, body, extra = {}) => {
      res.writeHead(status, { "Content-Type": "application/json", ...extra });
      res.end(JSON.stringify(body));
    };

    if (
      url.pathname === "/.well-known/oauth-protected-resource" ||
      url.pathname === "/.well-known/oauth-protected-resource/mcp"
    ) {
      sendJson(200, {
        resource: expectedResource,
        authorization_servers: [origin],
        bearer_methods_supported: ["header"],
        scopes_supported: ["mcp:read", "mcp:write"],
      });
      return;
    }

    if (url.pathname === "/.well-known/oauth-authorization-server") {
      sendJson(200, {
        issuer: origin,
        authorization_endpoint: `${origin}/oauth/authorize`,
        token_endpoint: `${origin}/oauth/token`,
        registration_endpoint: `${origin}/oauth/register`,
        revocation_endpoint: `${origin}/oauth/revoke`,
        response_types_supported: ["code"],
        grant_types_supported: ["authorization_code", "refresh_token"],
        token_endpoint_auth_methods_supported: ["none", "client_secret_post"],
        code_challenge_methods_supported: ["S256"],
        scopes_supported: ["mcp:read", "mcp:write"],
        client_id_metadata_document_supported: true,
      });
      return;
    }

    if (url.pathname === "/api/v1/auth/status") {
      sendJson(200, { authenticated: true, csrf_token: "mock-csrf-token" });
      return;
    }

    if (url.pathname === "/api/v1/oauth/authorize/context") {
      const clientId = url.searchParams.get("client_id") || "";
      const client = clients.get(clientId);
      if (!client) {
        sendJson(400, { code: "INVALID_CLIENT" });
        return;
      }
      sendJson(200, {
        context: {
          client_id: client.client_id,
          client_name: client.client_name,
          registration_kind: client.registration_kind,
          redirect_uri: url.searchParams.get("redirect_uri"),
          resource_audience: url.searchParams.get("resource") || expectedResource,
          state: url.searchParams.get("state"),
          agent_uid: "agt_mock_1",
          agent_display_name: "Mock Agent",
          identity_mode: "user_delegated",
          requested_scopes: [
            { scope: "mcp:read", access_level: "read", label_zh: "只读", label_en: "Read" },
            { scope: "mcp:write", access_level: "write", label_zh: "写入", label_en: "Write" },
          ],
          available_projects: [
            {
              project_uid: "prj_mock_1",
              project_name: "Mock Project",
              user_role: "project_admin",
              agent_role: "editor",
            },
          ],
          expires_in_secs: 900,
          risk_notices_zh: ["中文风险"],
          risk_notices_en: ["English risk"],
        },
      });
      return;
    }

    if (url.pathname === "/api/v1/oauth/delegations" && req.method === "GET") {
      sendJson(200, { delegations: [...delegations.values()] });
      return;
    }

    if (req.method === "DELETE" && url.pathname === "/mcp") {
      res.writeHead(204);
      res.end();
      return;
    }

    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", () => {
      const ct = String(req.headers["content-type"] || "");
      const body = ct.includes("application/x-www-form-urlencoded")
        ? Object.fromEntries(new URLSearchParams(raw))
        : raw.trim()
          ? JSON.parse(raw)
          : {};

      if (url.pathname === "/api/v1/auth/login") {
        sendJson(
          200,
          { csrf_token: "mock-csrf-token", user: { user_uid: "usr_mock_1" } },
          { "Set-Cookie": "nookrel_session=mock-human-sess; Path=/; HttpOnly" },
        );
        return;
      }

      if (url.pathname === "/oauth/register") {
        const cid = `oac_${seq++}`;
        const rec = {
          client_id: cid,
          client_name: body.client_name || "Mock",
          registration_kind: body.registration_kind || "dynamic",
          redirect_uris: body.redirect_uris || [],
          allowed_scopes: body.allowed_scopes || ["mcp:read"],
        };
        clients.set(cid, rec);
        sendJson(201, rec);
        return;
      }

      if (url.pathname === "/api/v1/oauth/authorize/decision") {
        const redir = new URL(body.redirect_uri);
        if (body.decision === "deny") {
          redir.searchParams.set("error", "access_denied");
          if (body.state) redir.searchParams.set("state", body.state);
          sendJson(200, {
            decision: "deny",
            redirect_url: redir.toString(),
            error: "access_denied",
            state: body.state || null,
          });
          return;
        }
        const code = `nko_code_${seq++}`;
        codes.set(code, {
          client_id: body.client_id,
          redirect_uri: body.redirect_uri,
          code_challenge: body.code_challenge,
          resource: body.resource || expectedResource,
          scope: body.scope || "mcp:read",
          used: false,
        });
        redir.searchParams.set("code", code);
        if (body.state) redir.searchParams.set("state", body.state);
        sendJson(200, {
          decision: "approve",
          redirect_url: redir.toString(),
          code,
          state: body.state || null,
        });
        return;
      }

      if (url.pathname === "/oauth/token") {
        if (body.grant_type === "authorization_code") {
          const rec = codes.get(body.code);
          if (!rec || rec.used || rec.client_id !== body.client_id || rec.redirect_uri !== body.redirect_uri) {
            sendJson(400, { error: "invalid_grant", error_description: "invalid code or redirect_uri" });
            return;
          }
          const derived = crypto.createHash("sha256").update(String(body.code_verifier || "")).digest("base64url");
          if (derived !== rec.code_challenge) {
            sendJson(400, { error: "invalid_grant", error_description: "pkce mismatch" });
            return;
          }
          rec.used = true;
          const delUid = `odl_${seq++}`;
          const familyUid = `fam_${seq++}`;
          const at = `nko_at_${seq++}`;
          const rt = `nko_rt_${seq++}`;
          delegations.set(delUid, { delegation_uid: delUid, status: "active" });
          tokens.set(at, { kind: "access", familyUid, delUid, resource: rec.resource, revoked: false });
          tokens.set(rt, { kind: "refresh", familyUid, delUid, resource: rec.resource, rotated: false, revoked: false });
          sendJson(200, {
            access_token: at,
            token_type: "Bearer",
            expires_in: 900,
            refresh_token: rt,
            scope: rec.scope,
            resource: rec.resource,
            delegation_uid: delUid,
            identity_mode: "user_delegated",
          });
          return;
        }
        if (body.grant_type === "refresh_token") {
          const rtRec = tokens.get(body.refresh_token);
          if (!rtRec || rtRec.kind !== "refresh") {
            sendJson(400, { error: "invalid_grant" });
            return;
          }
          if (rtRec.rotated || rtRec.revoked) {
            // Reuse detected: revoke entire family + delegation!
            for (const t of tokens.values()) {
              if (t.familyUid === rtRec.familyUid) t.revoked = true;
            }
            const d = delegations.get(rtRec.delUid);
            if (d) d.status = "revoked";
            sendJson(400, { error: "invalid_grant", error_description: "refresh reuse detected" });
            return;
          }
          rtRec.rotated = true;
          const at = `nko_at_${seq++}`;
          const rt = `nko_rt_${seq++}`;
          tokens.set(at, { kind: "access", familyUid: rtRec.familyUid, delUid: rtRec.delUid, resource: rtRec.resource, revoked: false });
          tokens.set(rt, { kind: "refresh", familyUid: rtRec.familyUid, delUid: rtRec.delUid, resource: rtRec.resource, rotated: false, revoked: false });
          sendJson(200, {
            access_token: at,
            token_type: "Bearer",
            expires_in: 900,
            refresh_token: rt,
            scope: "mcp:read mcp:write",
            resource: rtRec.resource,
            delegation_uid: rtRec.delUid,
            identity_mode: "user_delegated",
          });
          return;
        }
        sendJson(400, { error: "unsupported_grant_type" });
        return;
      }

      if (url.pathname === "/oauth/revoke") {
        const t = tokens.get(body.token);
        if (t) t.revoked = true;
        sendJson(200, { revoked: true });
        return;
      }

      const delMatch = url.pathname.match(/^\/api\/v1\/oauth\/delegations\/([^/]+)\/revoke$/);
      if (delMatch) {
        const uid = decodeURIComponent(delMatch[1]);
        const d = delegations.get(uid);
        if (d) d.status = "revoked";
        for (const t of tokens.values()) {
          if (t.delUid === uid) t.revoked = true;
        }
        sendJson(200, { delegation: d ?? { delegation_uid: uid, status: "revoked" } });
        return;
      }

      if (url.pathname === "/mcp") {
        const auth = String(req.headers.authorization || "");
        if (!auth.startsWith("Bearer ")) {
          sendJson(
            401,
            { code: "UNAUTHORIZED" },
            { "WWW-Authenticate": `Bearer resource_metadata="${origin}/.well-known/oauth-protected-resource"` },
          );
          return;
        }
        const tok = auth.slice("Bearer ".length).trim();
        const rec = tokens.get(tok);
        if (!rec || rec.kind !== "access" || rec.revoked) {
          sendJson(401, { code: "TOKEN_REVOKED" });
          return;
        }
        if (rec.resource !== expectedResource) {
          sendJson(403, { code: "INVALID_AUDIENCE" });
          return;
        }
        if (body.method === "initialize") {
          sendJson(
            200,
            {
              jsonrpc: "2.0",
              id: body.id,
              result: { protocolVersion: "2025-11-25", capabilities: { tools: {} } },
            },
            { "Mcp-Session-Id": `mcps_oauth_${seq++}` },
          );
          return;
        }
        if (body.method === "notifications/initialized") {
          res.writeHead(202);
          res.end();
          return;
        }
        if (body.method === "tools/list") {
          sendJson(200, {
            jsonrpc: "2.0",
            id: body.id,
            result: { tools: [{ name: "nookrel.diag.progress_probe", description: "Probe" }] },
          });
          return;
        }
        if (body.method === "tools/call") {
          sendJson(200, {
            jsonrpc: "2.0",
            id: body.id,
            result: { isError: false, content: [{ type: "text", text: '{"status":"completed"}' }] },
          });
          return;
        }
      }

      sendJson(404, { code: "NOT_FOUND" });
    });
  });

  const FETCH_BAD_PORTS = new Set([1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6697, 10080]);
  return new Promise((resolve) => {
    const tryListen = () => {
      server.listen(0, "127.0.0.1", () => {
        const addr = server.address();
        if (FETCH_BAD_PORTS.has(addr.port)) {
          server.close(() => tryListen());
          return;
        }
        resolve({ server, baseUrl: `http://127.0.0.1:${addr.port}` });
      });
    };
    tryListen();
  });
}

test("nk-mcp-client verifies full T136 OAuth 2.1 + PKCE + rotation/reuse + revocation contract", async () => {
  const pkce = generatePkcePair();
  assert.equal(pkce.codeChallengeMethod, "S256");
  assert.ok(pkce.codeVerifier.length >= 43);
  assert.ok(pkce.codeChallenge.length >= 43);

  const { server, baseUrl } = await startMockOAuthMcpServer();
  try {
    const summary = await verifyT136({
      baseUrl,
      username: "human_demo",
      password: "mock-password-placeholder",
    });
    assert.equal(summary.ok, true);
    assert.ok(summary.total_checks >= 20, `expected >=20 checks, got ${summary.total_checks}`);
  } finally {
    await new Promise((r) => server.close(r));
  }
});

function startMockT137DualChannelServer() {
  const restTok = "rest-t137-valid";
  const mcpTok = "mcp-t137-valid";
  const unappRestTok = "rest-t137-unapproved";
  const unappMcpTok = "mcp-t137-unapproved";
  const projectUid = "prj_t137_1";
  const unauthProjUid = "prj_t137_forbidden";
  const agentTaskUid = "tsk_agent_1";

  let seq = 1;
  const tasks = new Map([
    [
      agentTaskUid,
      {
        task_uid: agentTaskUid,
        project_uid: projectUid,
        title: "Assigned to Agent",
        status: "todo",
        version: 1,
        assignee_kind: "agent",
      },
    ],
  ]);
  const comments = new Map();
  const docs = new Map();
  const activity = [{ activity_uid: "act_0", action: "project.created", channel: "web" }];

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    const locale = req.headers["x-nookrel-locale"] === "zh-CN" ? "zh-CN" : "en";
    const auth = String(req.headers.authorization || "");
    const tok = auth.startsWith("Bearer ") ? auth.slice("Bearer ".length).trim() : "";

    const sendJson = (status, body, extra = {}) => {
      res.writeHead(status, { "Content-Type": "application/json", ...extra });
      res.end(JSON.stringify(body));
    };

    if (req.method === "DELETE" && url.pathname === "/mcp") {
      res.writeHead(204);
      res.end();
      return;
    }

    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", () => {
      const body = raw.trim() ? JSON.parse(raw) : {};
      const isUnapproved = tok === unappRestTok || tok === unappMcpTok;

      // --- Shared handlers ---
      const doCreateTask = (pUid, input) => {
        if (isUnapproved) return { err: { status: 403, code: "APPROVAL_REQUIRED" } };
        const uid = `tsk_${seq++}`;
        const rec = {
          task_uid: uid,
          project_uid: pUid,
          title: input.title,
          description: input.description || "",
          priority: input.priority || "medium",
          status: input.status || "todo",
          version: 1,
          assignee_kind: "human",
        };
        tasks.set(uid, rec);
        return { data: rec };
      };
      const doUpdateTask = (tUid, input) => {
        const rec = tasks.get(tUid);
        if (!rec) return { err: { status: 404, code: "NOT_FOUND" } };
        if (input.expected_version !== rec.version) {
          return { err: { status: 409, code: "VERSION_CONFLICT", current_version: rec.version } };
        }
        rec.title = input.title ?? rec.title;
        rec.version += 1;
        return { data: { ...rec } };
      };
      const doCompleteTask = (tUid, input) => {
        const rec = tasks.get(tUid);
        if (!rec) return { err: { status: 404, code: "NOT_FOUND" } };
        if (rec.assignee_kind === "agent") {
          return { err: { status: 409, code: "AGENT_TASK_REQUIRES_DELIVERY_FLOW" } };
        }
        if (input.expected_version !== rec.version) {
          return { err: { status: 409, code: "VERSION_CONFLICT", current_version: rec.version } };
        }
        rec.status = "done";
        rec.version += 1;
        return { data: { ...rec } };
      };
      const doCreateDoc = (pUid, input) => {
        const uid = `doc_${seq++}`;
        const blocks = (input.blocks || []).map((b, i) => ({
          block_uid: `blk_${uid}_${i}`,
          block_type: b.block_type || "paragraph",
          content: b.content || [],
        }));
        const rec = {
          doc_uid: uid,
          project_uid: pUid,
          title: input.title,
          current_version: 1,
          version: 1,
          blocks,
          versions: [{ version: 1, summary: "initial" }],
        };
        docs.set(uid, rec);
        return { data: rec };
      };
      const doLocalEditDoc = (dUid, input) => {
        const rec = docs.get(dUid);
        if (!rec) return { err: { status: 404, code: "NOT_FOUND" } };
        if (input.expected_version !== rec.current_version) {
          return { err: { status: 409, code: "VERSION_CONFLICT", current_version: rec.current_version } };
        }
        for (const op of input.ops || []) {
          const blk = rec.blocks.find((b) => b.block_uid === op.block_uid);
          if (blk && op.op === "update") blk.content = op.content;
        }
        rec.current_version += 1;
        rec.version = rec.current_version;
        rec.versions.push({ version: rec.current_version, summary: "edit" });
        return { data: rec };
      };

      // --- REST endpoints ---
      if (url.pathname.startsWith("/api/v1/ext/")) {
        if (tok !== restTok && tok !== unappRestTok) {
          sendJson(401, { code: "UNAUTHORIZED" });
          return;
        }
        if (url.pathname === "/api/v1/ext/projects") {
          sendJson(200, { items: [{ project_uid: projectUid, name: "Parity Project" }] });
          return;
        }
        if (url.pathname === `/api/v1/ext/projects/${unauthProjUid}`) {
          sendJson(404, { code: "PROJECT_NOT_FOUND" });
          return;
        }
        if (url.pathname === `/api/v1/ext/projects/${projectUid}`) {
          sendJson(200, { project: { project_uid: projectUid, name: "Parity Project" } });
          return;
        }
        if (url.pathname === `/api/v1/ext/projects/${projectUid}/progress`) {
          sendJson(200, { progress: { project_uid: projectUid, total_tasks: tasks.size } });
          return;
        }
        if (url.pathname === `/api/v1/ext/projects/${projectUid}/activity`) {
          sendJson(200, { items: activity });
          return;
        }
        if (url.pathname === "/api/v1/ext/projects/creation-requests" && req.method === "POST") {
          sendJson(201, { request: { request_uid: `pcr_${seq++}`, status: "pending_approval" } });
          return;
        }
        if (url.pathname === "/api/v1/ext/search") {
          const q = (url.searchParams.get("q") || "").toLowerCase();
          const hits = [...tasks.values()]
            .filter((t) => t.title.toLowerCase().includes(q))
            .map((t) => ({ entity_uid: t.task_uid, title: t.title }));
          sendJson(200, { items: hits });
          return;
        }
        if (url.pathname === `/api/v1/ext/projects/${projectUid}/tasks` && req.method === "GET") {
          sendJson(200, { items: [...tasks.values()] });
          return;
        }
        if (url.pathname === `/api/v1/ext/projects/${projectUid}/tasks` && req.method === "POST") {
          const out = doCreateTask(projectUid, body);
          if (out.err) return sendJson(out.err.status, out.err);
          sendJson(201, { task: out.data });
          return;
        }
        const taskMatch = url.pathname.match(/^\/api\/v1\/ext\/projects\/([^/]+)\/tasks\/([^/]+)$/);
        if (taskMatch) {
          const tUid = decodeURIComponent(taskMatch[2]);
          if (req.method === "GET") {
            const rec = tasks.get(tUid);
            return rec ? sendJson(200, { task: rec }) : sendJson(404, { code: "NOT_FOUND" });
          }
          if (req.method === "PATCH") {
            const out = doUpdateTask(tUid, body);
            return out.err ? sendJson(out.err.status, out.err) : sendJson(200, { task: out.data });
          }
        }
        const compMatch = url.pathname.match(/^\/api\/v1\/ext\/projects\/([^/]+)\/tasks\/([^/]+)\/complete$/);
        if (compMatch) {
          const out = doCompleteTask(decodeURIComponent(compMatch[2]), body);
          return out.err ? sendJson(out.err.status, out.err) : sendJson(200, { task: out.data });
        }
        const cmtMatch = url.pathname.match(/^\/api\/v1\/ext\/projects\/([^/]+)\/tasks\/([^/]+)\/comments$/);
        if (cmtMatch) {
          const tUid = decodeURIComponent(cmtMatch[2]);
          const list = comments.get(tUid) || [];
          if (req.method === "GET") return sendJson(200, { items: list });
          const c = { comment_uid: `cmt_${seq++}`, task_uid: tUid, body: body.body };
          list.push(c);
          comments.set(tUid, list);
          return sendJson(201, { comment: c });
        }
        if (url.pathname === `/api/v1/ext/projects/${projectUid}/docs` && req.method === "GET") {
          sendJson(200, { items: [...docs.values()] });
          return;
        }
        if (url.pathname === `/api/v1/ext/projects/${projectUid}/docs` && req.method === "POST") {
          const out = doCreateDoc(projectUid, body);
          sendJson(201, { doc: out.data });
          return;
        }
        const docMatch = url.pathname.match(/^\/api\/v1\/ext\/projects\/([^/]+)\/docs\/([^/]+)(?:\/(.*))?$/);
        if (docMatch) {
          const dUid = decodeURIComponent(docMatch[2]);
          const sub = docMatch[3] || "";
          const rec = docs.get(dUid);
          if (!rec) return sendJson(404, { code: "NOT_FOUND" });
          if (!sub) return sendJson(200, { doc: rec });
          if (sub === "blocks") return sendJson(200, { blocks: rec.blocks });
          if (sub === "diff-preview") return sendJson(200, { diff: { ops: body.ops || [] } });
          if (sub === "local-edit") {
            const out = doLocalEditDoc(dUid, body);
            return out.err ? sendJson(out.err.status, out.err) : sendJson(200, { doc: out.data });
          }
          if (sub === "versions") return sendJson(200, { versions: rec.versions });
        }
        sendJson(404, { code: "NOT_FOUND" });
        return;
      }

      // --- MCP endpoint ---
      if (url.pathname === "/mcp") {
        if (tok !== mcpTok && tok !== unappMcpTok) {
          sendJson(401, { code: "UNAUTHORIZED" });
          return;
        }
        if (body.method === "initialize") {
          sendJson(
            200,
            { jsonrpc: "2.0", id: body.id, result: { protocolVersion: "2025-11-25", capabilities: { tools: {} } } },
            { "Mcp-Session-Id": `mcps_t137_${seq++}` },
          );
          return;
        }
        if (body.method === "notifications/initialized") {
          res.writeHead(202);
          res.end();
          return;
        }
        if (body.method === "tools/list") {
          const tools = T137_ALL_TOOL_NAMES.map((name) => ({
            name,
            description: locale === "zh-CN" ? `中文工具说明 ${name}` : `English tool description ${name}`,
            inputSchema: { type: "object", properties: {} },
          }));
          sendJson(200, { jsonrpc: "2.0", id: body.id, result: { tools } });
          return;
        }
        if (body.method === "tools/call") {
          const name = body.params?.name;
          const args = body.params?.arguments || {};
          const okWrap = (data) =>
            sendJson(200, {
              jsonrpc: "2.0",
              id: body.id,
              result: {
                isError: false,
                structuredContent: { tool: name, channel: "mcp", identity_mode: "independent_service", data },
                content: [{ type: "text", text: JSON.stringify({ tool: name, channel: "mcp", data }) }],
              },
            });
          const errWrap = (err) =>
            sendJson(200, {
              jsonrpc: "2.0",
              id: body.id,
              result: {
                isError: true,
                structuredContent: err,
                content: [{ type: "text", text: JSON.stringify(err) }],
              },
            });

          if (name === "nookrel.projects.list") return okWrap({ items: [{ project_uid: projectUid, name: "Parity Project" }] });
          if (name === "nookrel.projects.get") {
            if (args.project_uid === unauthProjUid) return errWrap({ status: 404, code: "PROJECT_NOT_FOUND" });
            return okWrap({ project_uid: projectUid, name: "Parity Project" });
          }
          if (name === "nookrel.projects.progress") return okWrap({ project_uid: projectUid, total_tasks: tasks.size });
          if (name === "nookrel.projects.activity") return okWrap({ items: activity });
          if (name === "nookrel.projects.request_create") return okWrap({ request_uid: `pcr_${seq++}`, status: "pending_approval" });
          if (name === "nookrel.search.query") {
            const q = String(args.q || "").toLowerCase();
            return okWrap({
              items: [...tasks.values()]
                .filter((t) => t.title.toLowerCase().includes(q))
                .map((t) => ({ entity_uid: t.task_uid, title: t.title })),
            });
          }
          if (name === "nookrel.tasks.list") return okWrap({ items: [...tasks.values()] });
          if (name === "nookrel.tasks.get") return okWrap(tasks.get(args.task_uid));
          if (name === "nookrel.tasks.create") {
            const out = doCreateTask(args.project_uid, args);
            return out.err ? errWrap(out.err) : okWrap(out.data);
          }
          if (name === "nookrel.tasks.update") {
            const out = doUpdateTask(args.task_uid, args);
            return out.err ? errWrap(out.err) : okWrap(out.data);
          }
          if (name === "nookrel.tasks.complete") {
            const out = doCompleteTask(args.task_uid, args);
            return out.err ? errWrap(out.err) : okWrap(out.data);
          }
          if (name === "nookrel.tasks.comments.list") return okWrap({ items: comments.get(args.task_uid) || [] });
          if (name === "nookrel.tasks.comments.create") {
            const list = comments.get(args.task_uid) || [];
            const c = { comment_uid: `cmt_${seq++}`, task_uid: args.task_uid, body: args.body };
            list.push(c);
            comments.set(args.task_uid, list);
            return okWrap(c);
          }
          if (name === "nookrel.docs.list") return okWrap({ items: [...docs.values()] });
          if (name === "nookrel.docs.get") return okWrap(docs.get(args.doc_uid));
          if (name === "nookrel.docs.read_blocks") return okWrap({ blocks: docs.get(args.doc_uid)?.blocks || [] });
          if (name === "nookrel.docs.create") return okWrap(doCreateDoc(args.project_uid, args).data);
          if (name === "nookrel.docs.diff_preview") return okWrap({ ops: args.ops || [] });
          if (name === "nookrel.docs.local_edit") {
            const out = doLocalEditDoc(args.doc_uid, args);
            return out.err ? errWrap(out.err) : okWrap(out.data);
          }
          if (name === "nookrel.docs.versions") return okWrap({ versions: docs.get(args.doc_uid)?.versions || [] });
          return errWrap({ status: 404, code: "UNKNOWN_TOOL" });
        }
      }
      sendJson(404, { code: "NOT_FOUND" });
    });
  });

  const FETCH_BAD_PORTS = new Set([1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6697, 10080]);
  return new Promise((resolve) => {
    const tryListen = () => {
      server.listen(0, "127.0.0.1", () => {
        const addr = server.address();
        if (FETCH_BAD_PORTS.has(addr.port)) {
          server.close(() => tryListen());
          return;
        }
        resolve({
          server,
          baseUrl: `http://127.0.0.1:${addr.port}`,
          restTok,
          mcpTok,
          unappRestTok,
          unappMcpTok,
          projectUid,
          unauthProjUid,
          agentTaskUid,
        });
      });
    };
    tryListen();
  });
}

test("nk-mcp-client verifies full T137 dual-channel REST vs MCP parity across all 20 collab tools", async () => {
  const sampleParsed = parseMcpToolResult({ json: { result: { isError: false, structuredContent: { data: { ok: 1 } } } } });
  assert.equal(sampleParsed.isError, false);
  assert.equal(sampleParsed.payload.data.ok, 1);

  const env = await startMockT137DualChannelServer();
  try {
    const summary = await verifyT137({
      baseUrl: env.baseUrl,
      restToken: env.restTok,
      mcpToken: env.mcpTok,
      projectUid: env.projectUid,
      unauthorizedProjectUid: env.unauthProjUid,
      ownerUserUid: "usr_owner_1",
      agentTaskUid: env.agentTaskUid,
      unapprovedRestToken: env.unappRestTok,
      unapprovedToken: env.unappMcpTok,
    });
    assert.equal(summary.ok, true);
    assert.ok(summary.total_checks >= 25, `expected >=25 parity checks, got ${summary.total_checks}`);
  } finally {
    await new Promise((r) => env.server.close(r));
  }
});

function startMockT138DualChannelServer() {
  const restTok = "rest-t138-valid";
  const mcpTok = "mcp-t138-valid";
  const revokedTok = "mcp-t138-revoked";
  const projectUid = "prj_t138_1";
  const sensitiveTableUid = "tbl_sensitive_1";
  const runUid = "run_t138_1";
  const cancelRunUid = "run_t138_cancel";
  const retryRunUid = "run_t138_retry";

  let seq = 1;
  const tables = new Map();
  const workbooks = new Map();
  const uploads = new Map();
  const files = new Map();
  const plans = new Map();
  const approvals = new Map();
  const resultRefs = new Map();
  const canceledRuns = new Set();
  const retriedKeys = new Set();

  const fakeXlsx = Buffer.from("PK\x03\x04mock-editable-xlsx-bytes", "latin1");
  const fakeXlsxB64 = fakeXlsx.toString("base64");
  const fakeXlsxSha = crypto.createHash("sha256").update(fakeXlsx).digest("hex");

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    const locale = req.headers["x-nookrel-locale"] === "zh-CN" ? "zh-CN" : "en";
    const auth = String(req.headers.authorization || "");
    const tok = auth.startsWith("Bearer ") ? auth.slice("Bearer ".length).trim() : "";

    const sendJson = (status, body, extra = {}) => {
      res.writeHead(status, { "Content-Type": "application/json", ...extra });
      res.end(JSON.stringify(body));
    };

    if (req.method === "DELETE" && url.pathname === "/mcp") {
      res.writeHead(204);
      res.end();
      return;
    }

    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", () => {
      const body = raw.trim() ? JSON.parse(raw) : {};

      // --- REST endpoints ---
      if (url.pathname.startsWith("/api/v1/ext/")) {
        if (tok !== restTok) return sendJson(401, { code: "UNAUTHORIZED" });

        if (url.pathname === `/api/v1/ext/projects/${projectUid}/tables`) {
          return sendJson(200, { items: [...tables.values()] });
        }
        const tblMatch = url.pathname.match(/^\/api\/v1\/ext\/projects\/[^/]+\/tables\/([^/]+)(?:\/(.*))?$/);
        if (tblMatch) {
          const tUid = decodeURIComponent(tblMatch[1]);
          const sub = tblMatch[2] || "";
          if (tUid === sensitiveTableUid && sub === "records/query") {
            return sendJson(200, { items: [{ record_uid: "rec_s1", values: { secret_col: "***REDACTED***" } }] });
          }
          const t = tables.get(tUid);
          if (!t) return sendJson(404, { code: "NOT_FOUND" });
          if (!sub) return sendJson(200, { table: t });
          if (sub === "views") return sendJson(200, { views: t.views });
          if (sub === "records/query") return sendJson(200, { items: t.records });
          if (sub === "records/aggregate") return sendJson(200, { aggregate: { op: "sum", value: 10, count: t.records.length } });
          if (sub === "export") return sendJson(200, { export: { format: "csv", content: "Name,Qty\nNodeA,3\nNodeB,7\n" } });
        }

        if (url.pathname === `/api/v1/ext/projects/${projectUid}/workbooks`) {
          return sendJson(200, { items: [...workbooks.values()] });
        }
        const wbMatch = url.pathname.match(/^\/api\/v1\/ext\/projects\/[^/]+\/workbooks\/([^/]+)(?:\/(.*))?$/);
        if (wbMatch) {
          const wUid = decodeURIComponent(wbMatch[1]);
          const sub = wbMatch[2] || "";
          const wb = workbooks.get(wUid);
          if (!wb) return sendJson(404, { code: "NOT_FOUND" });
          if (sub === "sheets") return sendJson(200, { sheets: wb.sheets });
          if (sub === "ranges/read") return sendJson(200, { range: { rows: [[35, 70]] } });
          if (sub === "versions") return sendJson(200, { versions: wb.versions });
          if (sub === "export") {
            return sendJson(200, { export: { format: "xlsx", content_base64: fakeXlsxB64, sha256: fakeXlsxSha, calamine_verified: true } });
          }
        }

        if (url.pathname === `/api/v1/ext/projects/${projectUid}/files`) {
          return sendJson(200, { items: [...files.values()] });
        }
        const fMatch = url.pathname.match(/^\/api\/v1\/ext\/projects\/[^/]+\/files\/([^/]+)(?:\/(.*))?$/);
        if (fMatch) {
          const fUid = decodeURIComponent(fMatch[1]);
          const sub = fMatch[2] || "";
          const f = files.get(fUid);
          if (!f) return sendJson(404, { code: "NOT_FOUND" });
          if (sub === "versions") return sendJson(200, { current_version: f.versions.length, versions: f.versions });
          if (sub === "parse-status") return sendJson(200, { parse: { parse_status: "ready" } });
          if (sub === "download") {
            const vUid = url.searchParams.get("version_uid");
            const ver = vUid ? f.versions.find((v) => v.version_uid === vUid) : f.versions[f.versions.length - 1];
            res.writeHead(200, { "Content-Type": "application/octet-stream" });
            res.end(ver.bytes);
            return;
          }
        }

        const aprMatch = url.pathname.match(/^\/api\/v1\/ext\/projects\/[^/]+\/ai\/approvals\/([^/]+)$/);
        if (aprMatch) {
          const apr = approvals.get(decodeURIComponent(aprMatch[1]));
          return apr ? sendJson(200, { approval: apr }) : sendJson(404, { code: "NOT_FOUND" });
        }

        const resVerMatch = url.pathname.match(/^\/api\/v1\/ext\/projects\/[^/]+\/resources\/file\/([^/]+)\/versions$/);
        if (resVerMatch) {
          const f = files.get(decodeURIComponent(resVerMatch[1]));
          return f ? sendJson(200, { versions: f.versions }) : sendJson(404, { code: "NOT_FOUND" });
        }

        const runMatch = url.pathname.match(/^\/api\/v1\/ext\/projects\/[^/]+\/ai\/runs\/([^/]+)$/);
        if (runMatch) {
          const rUid = decodeURIComponent(runMatch[1]);
          const refUid = `ref_${seq++}`;
          resultRefs.set(refUid, { ref_uid: refUid, run_uid: rUid, status: "active" });
          return sendJson(200, { run_uid: rUid, steps: [{ step_uid: "stp_1" }], result_ref_uid: refUid });
        }

        const refMatch = url.pathname.match(/^\/api\/v1\/ext\/result-refs\/([^/]+)$/);
        if (refMatch) {
          const r = resultRefs.get(decodeURIComponent(refMatch[1]));
          return r ? sendJson(200, { result_ref: r }) : sendJson(404, { code: "NOT_FOUND" });
        }

        return sendJson(404, { code: "NOT_FOUND" });
      }

      // --- MCP endpoint ---
      if (url.pathname === "/mcp") {
        if (tok === revokedTok || tok !== mcpTok) return sendJson(401, { code: "TOKEN_REVOKED" });
        if (body.method === "initialize") {
          return sendJson(
            200,
            { jsonrpc: "2.0", id: body.id, result: { protocolVersion: "2025-11-25", capabilities: { tools: {} } } },
            { "Mcp-Session-Id": `mcps_t138_${seq++}` },
          );
        }
        if (body.method === "notifications/initialized") {
          res.writeHead(202);
          res.end();
          return;
        }
        if (body.method === "tools/list") {
          const tools = T138_ALL_TOOL_NAMES.map((name) => ({
            name,
            description: locale === "zh-CN" ? `中文数据执行工具 ${name}` : `English data/exec tool ${name}`,
            inputSchema: { type: "object", properties: {} },
          }));
          return sendJson(200, { jsonrpc: "2.0", id: body.id, result: { tools } });
        }
        if (body.method === "tools/call") {
          const name = body.params?.name;
          const args = body.params?.arguments || {};
          const okWrap = (data) =>
            sendJson(200, {
              jsonrpc: "2.0",
              id: body.id,
              result: {
                isError: false,
                structuredContent: { tool: name, channel: "mcp", data },
                content: [{ type: "text", text: JSON.stringify({ tool: name, channel: "mcp", data }) }],
              },
            });
          const errWrap = (err) =>
            sendJson(200, {
              jsonrpc: "2.0",
              id: body.id,
              result: { isError: true, structuredContent: err, content: [{ type: "text", text: JSON.stringify(err) }] },
            });

          // Tables
          if (name === "nookrel.tables.create") {
            const tUid = `tbl_${seq++}`;
            const fields = (args.initial_fields || []).map((f) => ({ ...f, field_uid: `fld_${seq++}` }));
            const rec = { table_uid: tUid, name: args.name, fields, views: [{ view_uid: `vw_${seq++}`, name: "Default" }], records: [] };
            tables.set(tUid, rec);
            return okWrap(rec);
          }
          if (name === "nookrel.tables.list") return okWrap({ items: [...tables.values()] });
          if (name === "nookrel.tables.schema.get") return okWrap(tables.get(args.table_uid));
          if (name === "nookrel.tables.fields.create") {
            const t = tables.get(args.table_uid);
            const f = { field_uid: `fld_${seq++}`, name: args.name, field_type: args.field_type || "text" };
            t.fields.push(f);
            return okWrap({ field: f, schema_version: 2 });
          }
          if (name === "nookrel.tables.fields.update") {
            return okWrap({ field: { field_uid: args.field_uid, description: args.description }, schema_version: 3 });
          }
          if (name === "nookrel.tables.relations.create") return okWrap({ relation_uid: `rel_${seq++}` });
          if (name === "nookrel.tables.formulas.validate") return okWrap({ valid: true, dependencies: [] });
          if (name === "nookrel.tables.formulas.set") {
            if (String(args.expression || "").includes(args.field_uid)) return errWrap({ status: 400, code: "CIRCULAR_FORMULA" });
            return okWrap({ valid: true });
          }
          if (name === "nookrel.tables.views.create") {
            const t = tables.get(args.table_uid);
            const v = { view_uid: `vw_${seq++}`, name: args.name };
            t.views.push(v);
            return okWrap(v);
          }
          if (name === "nookrel.tables.views.list") return okWrap({ views: tables.get(args.table_uid)?.views || [] });
          if (name === "nookrel.tables.records.batch") {
            const t = tables.get(args.table_uid);
            const created = (args.ops || []).map((op) => {
              const r = { record_uid: `rec_${seq++}`, values: op.values };
              t.records.push(r);
              return r;
            });
            return okWrap({ created, updated: [], deleted_record_uids: [] });
          }
          if (name === "nookrel.tables.records.query") {
            if (args.table_uid === sensitiveTableUid) {
              return okWrap({ items: [{ record_uid: "rec_s1", values: { secret_col: "***REDACTED***" } }] });
            }
            return okWrap({ items: tables.get(args.table_uid)?.records || [] });
          }
          if (name === "nookrel.tables.records.aggregate") {
            const t = tables.get(args.table_uid);
            return okWrap({ op: "sum", value: 10, count: t.records.length });
          }
          if (name === "nookrel.tables.autofill.run") {
            if (!args.approval_uid) {
              return errWrap({ status: 403, code: "APPROVAL_REQUIRED" });
            }
            return okWrap({ succeeded_count: 1 });
          }
          if (name === "nookrel.tables.export") return okWrap({ format: "csv", content: "Name,Qty\nNodeA,3\nNodeB,7\n" });

          // Workbooks
          if (name === "nookrel.workbooks.create") {
            const wbUid = `wb_${seq++}`;
            const shUid = `sh_${seq++}`;
            const wb = {
              workbook_uid: wbUid,
              name: args.name,
              active_sheet_uid: shUid,
              current_version: 1,
              sheets: [{ sheet_uid: shUid, name: "Sheet1" }],
              versions: [{ version: 1, label: "initial" }],
            };
            workbooks.set(wbUid, wb);
            return okWrap(wb);
          }
          if (name === "nookrel.workbooks.list") {
            return okWrap({ items: [...workbooks.values()], next_cursor: null, has_more: false, limit: args.limit ?? 50 });
          }
          if (name === "nookrel.workbooks.sheets.create") {
            const wb = workbooks.get(args.workbook_uid);
            wb.current_version += 1;
            const sh = { sheet_uid: `sh_${seq++}`, name: args.name || "Sheet2" };
            wb.sheets.push(sh);
            return okWrap({ sheet: sh, current_version: wb.current_version });
          }
          if (name === "nookrel.workbooks.sheets.list") return okWrap({ sheets: workbooks.get(args.workbook_uid)?.sheets || [] });
          if (name === "nookrel.workbooks.recalc") {
            const wb = workbooks.get(args.workbook_uid);
            wb.current_version += 1;
            return okWrap({ published_version: wb.current_version });
          }
          if (
            name === "nookrel.workbooks.ranges.write" ||
            name === "nookrel.workbooks.ranges.append" ||
            name === "nookrel.workbooks.ranges.format" ||
            name === "nookrel.workbooks.ranges.formula"
          ) {
            const wb = workbooks.get(args.workbook_uid);
            wb.current_version += 1;
            return okWrap({ version: wb.current_version });
          }
          if (name === "nookrel.workbooks.ranges.read") return okWrap({ rows: [[35, 70]] });
          if (name === "nookrel.workbooks.verify") return okWrap({ ok: true, formula_errors: [] });
          if (name === "nookrel.workbooks.versions.save") {
            const wb = workbooks.get(args.workbook_uid);
            wb.versions.push({ version: wb.current_version, label: args.label || "snap" });
            return okWrap({ version: wb.current_version });
          }
          if (name === "nookrel.workbooks.versions.list") return okWrap({ versions: workbooks.get(args.workbook_uid)?.versions || [] });
          if (name === "nookrel.workbooks.export") {
            return okWrap({ format: "xlsx", content_base64: fakeXlsxB64, sha256: fakeXlsxSha, calamine_verified: true });
          }

          // Files
          if (name === "nookrel.files.upload.create") {
            const sid = `ups_${seq++}`;
            uploads.set(sid, { session_uid: sid, file_name: args.file_name, target_file_uid: args.target_file_uid || null, chunks: [] });
            return okWrap({ session_uid: sid });
          }
          if (name === "nookrel.files.upload.chunk") {
            const u = uploads.get(args.session_uid);
            u.chunks[args.chunk_index] = Buffer.from(args.content_base64, "base64");
            return okWrap({ session_uid: args.session_uid, received_chunks: u.chunks.length });
          }
          if (name === "nookrel.files.upload.complete") {
            const u = uploads.get(args.session_uid);
            const bytes = Buffer.concat(u.chunks);
            const fUid = u.target_file_uid || `fil_${seq++}`;
            const existing = files.get(fUid) || { file_uid: fUid, name: u.file_name, versions: [] };
            const vNo = existing.versions.length + 1;
            const vUid = `fv_${seq++}`;
            existing.versions.push({ version_uid: vUid, version_no: vNo, bytes });
            files.set(fUid, existing);
            return okWrap({ file_uid: fUid, version_uid: vUid, version_no: vNo });
          }
          if (name === "nookrel.files.list") return okWrap({ items: [...files.values()] });
          if (name === "nookrel.files.versions") {
            const f = files.get(args.file_uid);
            return okWrap({ current_version: f.versions.length, versions: f.versions });
          }
          if (name === "nookrel.files.parse_status") return okWrap({ parse_status: "ready" });
          if (name === "nookrel.files.download") {
            const f = files.get(args.file_uid);
            const ver = args.version_uid
              ? f.versions.find((v) => v.version_uid === args.version_uid)
              : f.versions[f.versions.length - 1];
            return okWrap({
              file_uid: f.file_uid,
              version_uid: ver.version_uid,
              version_no: ver.version_no,
              content_base64: ver.bytes.toString("base64"),
            });
          }

          // Execution & Recovery
          if (name === "nookrel.plans.create") {
            const pUid = `pln_${seq++}`;
            plans.set(pUid, { plan_uid: pUid, title: args.title });
            return okWrap({ plan_uid: pUid, status: "preview" });
          }
          if (name === "nookrel.plans.submit") {
            const aUid = `apr_${seq++}`;
            approvals.set(aUid, { approval_uid: aUid, status: "pending" });
            return okWrap({ approval_uid: aUid, status: "pending" });
          }
          if (name === "nookrel.approvals.get") return okWrap(approvals.get(args.approval_uid));
          if (name === "nookrel.resources.versions") return okWrap({ versions: files.get(args.resource_uid)?.versions || [] });
          if (name === "nookrel.runs.get") {
            const refUid = `ref_${seq++}`;
            resultRefs.set(refUid, { ref_uid: refUid, run_uid: args.run_uid, status: "active" });
            return okWrap({ run_uid: args.run_uid, steps: [{ step_uid: "stp_1" }], result_ref_uid: refUid });
          }
          if (name === "nookrel.result_refs.get") return okWrap(resultRefs.get(args.ref_uid));
          if (name === "nookrel.runs.request_restore") {
            return okWrap({
              restore_plan_uid: `pln_rst_${seq++}`,
              approval_uid: `apr_rst_${seq++}`,
              approval_status: "pending",
              direct_mutation_performed: false,
            });
          }
          if (name === "nookrel.runs.cancel") {
            const already = canceledRuns.has(args.run_uid);
            canceledRuns.add(args.run_uid);
            return okWrap({ run_uid: args.run_uid, already_canceled: already });
          }
          if (name === "nookrel.runs.retry") {
            const replay = retriedKeys.has(args.idempotency_key);
            retriedKeys.add(args.idempotency_key);
            return okWrap({ run_uid: args.run_uid, idempotent_replay: replay });
          }

          return errWrap({ status: 404, code: "UNKNOWN_TOOL" });
        }
      }

      sendJson(404, { code: "NOT_FOUND" });
    });
  });

  const FETCH_BAD_PORTS = new Set([1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6697, 10080]);
  return new Promise((resolve) => {
    const tryListen = () => {
      server.listen(0, "127.0.0.1", () => {
        const addr = server.address();
        if (FETCH_BAD_PORTS.has(addr.port)) {
          server.close(() => tryListen());
          return;
        }
        resolve({
          server,
          baseUrl: `http://127.0.0.1:${addr.port}`,
          restTok,
          mcpTok,
          revokedTok,
          projectUid,
          sensitiveTableUid,
          runUid,
          cancelRunUid,
          retryRunUid,
        });
      });
    };
    tryListen();
  });
}

test("nk-mcp-client verifies full T138 dual-channel REST vs MCP parity across all 45 data/exec tools", async () => {
  assert.equal(T138_ALL_TOOL_NAMES.length, 45);
  const env = await startMockT138DualChannelServer();
  try {
    const summary = await verifyT138({
      baseUrl: env.baseUrl,
      restToken: env.restTok,
      mcpToken: env.mcpTok,
      revokedToken: env.revokedTok,
      projectUid: env.projectUid,
      sensitiveTableUid: env.sensitiveTableUid,
      sensitiveCanary: "TOP_SECRET_VALUE",
      autofillTableUid: env.sensitiveTableUid,
      autofillFieldUid: "fld_af_1",
      autofillRecordUid: "rec_af_1",
      approvalUid: "apr_valid_1",
      runUid: env.runUid,
      cancelRunUid: env.cancelRunUid,
      retryRunUid: env.retryRunUid,
    });
    assert.equal(summary.ok, true);
    assert.ok(summary.total_checks >= 40, `expected >=40 parity checks, got ${summary.total_checks}`);
  } finally {
    await new Promise((r) => env.server.close(r));
  }
});

function startMockT139Server() {
  let initialized = false;
  let seq = 1;
  const users = new Map(); // user_uid -> { user_uid, username, password, team_role }
  const sessions = new Map(); // sessToken -> { user_uid, csrf }
  const projects = new Map(); // project_uid -> { project_uid, name, members: Map<uid, rec>, activities: [] }
  const agents = new Map(); // agent_uid -> { ... }
  const tokensByUid = new Map(); // token_uid -> { ... }
  const tokensByRaw = new Map(); // raw -> token_uid
  const policies = new Map(); // `${project_uid}:${agent_uid}` -> policy
  const memberRequests = new Map(); // request_uid -> rec

  const MS_PER_DAY = 24 * 60 * 60 * 1000;

  function makeToken(agentUid, channel, label, ttlDays, origin, rotatedFrom = null) {
    const tokenUid = `atok_mock_${seq++}`;
    const raw = `nka_${channel}_${crypto.randomBytes(16).toString("hex")}`;
    const digest = crypto.createHash("sha256").update(raw).digest("base64url");
    const fingerprint = `sha256:${digest.slice(0, 12)}`;
    const prefix = `${raw.slice(0, 14)}...`;
    const now = Date.now();
    const expiresAtMs = now + ttlDays * MS_PER_DAY;
    const rec = {
      token_uid: tokenUid,
      agent_uid: agentUid,
      agent_name: agents.get(agentUid)?.display_name || "MockAgent",
      label,
      channel,
      project_uid: null,
      token_prefix: prefix,
      fingerprint,
      expires_at_ms: expiresAtMs,
      last_used_at_ms: null,
      revoked_at_ms: null,
      revoke_reason: "",
      rotated_from_token_uid: rotatedFrom,
      created_at_ms: now,
      status: "active",
      raw,
    };
    tokensByUid.set(tokenUid, rec);
    tokensByRaw.set(raw, tokenUid);
    return {
      meta: toTokenMeta(rec),
      once: {
        token_uid: tokenUid,
        agent_uid: agentUid,
        label,
        channel,
        project_uid: null,
        token_prefix: prefix,
        fingerprint,
        raw_token_once: raw,
        expires_at_ms: expiresAtMs,
        ttl_days: ttlDays,
        copy_config_json: JSON.stringify({ channel, url: origin }),
      },
    };
  }

  function toTokenMeta(rec) {
    const { raw: _omit, ...meta } = rec;
    return { ...meta, status: rec.revoked_at_ms ? "revoked" : "active" };
  }

  function buildGuide(origin, agentUid) {
    return {
      rest_base_url: `${origin}/api/v1/ext`,
      openapi_url: `${origin}/api/v1/openapi.json`,
      mcp_url: `${origin}/mcp`,
      oauth_protected_resource_url: `${origin}/.well-known/oauth-protected-resource`,
      oauth_auth_server_url: `${origin}/.well-known/oauth-authorization-server`,
      auth_summary: `agent=${agentUid}`,
      rest_curl_template: `curl -H "Authorization: Bearer <NOOKREL_REST_TOKEN>" "${origin}/api/v1/ext/meta"`,
      mcp_config_template: JSON.stringify({ url: `${origin}/mcp` }),
      auth_guide_zh: "独立通道凭据",
      auth_guide_en: "Isolated channel credentials",
      revocation_guide_zh: "单通道撤销隔离",
      revocation_guide_en: "Single-channel revocation isolation",
    };
  }

  function buildAgentDetail(agent, origin) {
    const toks = [...tokensByUid.values()]
      .filter((t) => t.agent_uid === agent.agent_uid)
      .map(toTokenMeta);
    return {
      ...agent,
      tokens: toks,
      recent_calls: [],
      connection_guide: buildGuide(origin, agent.agent_uid),
    };
  }

  function evaluateMemberChange(agentUid, projectUid, channel, input) {
    const proj = projects.get(projectUid);
    if (!proj) return { status: 404, body: { code: "NOT_FOUND", message: "project not found" } };
    const targetUid = String(input.target_user_uid || "").trim();
    const action = String(input.action || "").trim();
    const targetRole = String(input.target_role || "viewer").trim();
    if (targetUid === agentUid || agents.has(targetUid)) {
      return {
        status: 403,
        body: { code: "AGENT_SELF_OR_AGENT_AUTH_FORBIDDEN", message: "cannot modify self or agent" },
      };
    }
    if (action === "add_member" && targetRole !== "editor" && targetRole !== "viewer") {
      return {
        status: 403,
        body: { code: "AGENT_ROLE_CEILING_EXCEEDED", message: "role ceiling exceeded" },
      };
    }
    const pol = policies.get(`${projectUid}:${agentUid}`);
    if (!pol || !pol.enabled || !pol.allowed_user_uids.includes(targetUid)) {
      return {
        status: 403,
        body: { code: "MEMBER_NOT_IN_ALLOWLIST", message: "target user not in allowlist" },
      };
    }
    if (action === "add_member" && !pol.allowed_roles.includes(targetRole)) {
      return {
        status: 403,
        body: { code: "AGENT_ROLE_CEILING_EXCEEDED", message: "role not allowed by policy" },
      };
    }
    const reqUid = `amreq_mock_${seq++}`;
    const targetUser = users.get(targetUid);
    const rec = {
      request_uid: reqUid,
      project_uid: projectUid,
      agent_uid: agentUid,
      channel,
      action,
      target_user_uid: targetUid,
      target_username: targetUser?.username || targetUid,
      target_role: action === "remove_member" ? "editor" : targetRole,
      reason: input.reason || "",
      status: "pending_confirmation",
      decided_by_uid: null,
      decided_note: "",
      decided_at_ms: null,
      created_at_ms: Date.now(),
    };
    memberRequests.set(reqUid, rec);
    return { status: 201, body: { request: rec } };
  }

  function getSession(req) {
    const cookie = String(req.headers.cookie || "");
    const m = cookie.match(/nookrel_session=([^;]+)/);
    return m ? sessions.get(m[1]) || null : null;
  }

  function verifyChannelToken(req, expectedChannel) {
    const auth = String(req.headers.authorization || "");
    if (!auth.startsWith("Bearer ")) return { err: 401, code: "UNAUTHORIZED" };
    const raw = auth.slice("Bearer ".length).trim();
    const tid = tokensByRaw.get(raw);
    if (!tid) return { err: 401, code: "UNAUTHORIZED" };
    const tok = tokensByUid.get(tid);
    const ag = agents.get(tok.agent_uid);
    if (!ag || ag.status !== "active" || tok.revoked_at_ms) {
      return { err: 401, code: "TOKEN_REVOKED" };
    }
    if (tok.channel !== expectedChannel) {
      return { err: 403, code: "CHANNEL_MISMATCH" };
    }
    tok.last_used_at_ms = Date.now();
    return { tok, agent: ag };
  }

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    const origin = `http://${req.headers.host || "127.0.0.1"}`;
    const sendJson = (status, body, extra = {}) => {
      res.writeHead(status, { "Content-Type": "application/json", ...extra });
      res.end(JSON.stringify(body));
    };

    if (req.method === "DELETE" && url.pathname === "/mcp") {
      res.writeHead(204);
      res.end();
      return;
    }

    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", () => {
      const body = raw.trim() ? JSON.parse(raw) : {};

      if (url.pathname === "/api/v1/auth/status" && req.method === "GET") {
        const s = getSession(req);
        const u = s ? users.get(s.user_uid) : null;
        return sendJson(200, {
          initialized,
          authenticated: Boolean(s),
          csrf_token: s?.csrf || null,
          user: u ? { user_uid: u.user_uid, username: u.username, team_role: u.team_role } : null,
        });
      }

      if (url.pathname === "/api/v1/auth/setup" && req.method === "POST") {
        if (initialized) return sendJson(409, { code: "ALREADY_INITIALIZED" });
        initialized = true;
        const uid = `usr_root_${seq++}`;
        users.set(uid, {
          user_uid: uid,
          username: body.admin_username,
          password: body.admin_password,
          team_role: "root_admin",
        });
        return sendJson(201, {
          team_uid: "team_mock_1",
          team_name: body.team_name,
          admin_user_uid: uid,
          admin_username: body.admin_username,
          recovery_credential_once: `nkr_rec_${crypto.randomBytes(12).toString("hex")}`,
          saved_locale: "en",
        });
      }

      if (url.pathname === "/api/v1/auth/login" && req.method === "POST") {
        const u = [...users.values()].find(
          (x) => x.username === body.identifier && x.password === body.password,
        );
        if (!u) return sendJson(401, { code: "INVALID_CREDENTIALS" });
        const sid = `sess_${seq++}`;
        const csrf = `csrf_${seq++}`;
        sessions.set(sid, { user_uid: u.user_uid, csrf });
        return sendJson(
          200,
          {
            session_uid: sid,
            csrf_token: csrf,
            effective_locale: "en",
            user: { user_uid: u.user_uid, username: u.username, team_role: u.team_role },
          },
          { "Set-Cookie": `nookrel_session=${sid}; Path=/; HttpOnly` },
        );
      }

      if (url.pathname === "/api/v1/auth/admin/users" && req.method === "POST") {
        const uid = `usr_${seq++}`;
        users.set(uid, {
          user_uid: uid,
          username: body.username,
          password: body.password,
          team_role: body.team_role || "member",
        });
        return sendJson(201, { user_uid: uid, username: body.username, email: null });
      }

      if (url.pathname === "/api/v1/projects" && req.method === "POST") {
        const s = getSession(req);
        const puid = `prj_t139_${seq++}`;
        const members = new Map();
        if (s) {
          members.set(s.user_uid, { subject_uid: s.user_uid, subject_kind: "human", role: "project_admin" });
        }
        projects.set(puid, { project_uid: puid, name: body.name, members, activities: [] });
        return sendJson(201, { project: { project_uid: puid, name: body.name } });
      }

      const projMembersMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/members$/);
      if (projMembersMatch) {
        const p = projects.get(decodeURIComponent(projMembersMatch[1]));
        if (!p) return sendJson(404, { code: "NOT_FOUND" });
        if (req.method === "GET") {
          return sendJson(200, { members: [...p.members.values()] });
        }
        if (req.method === "POST") {
          p.members.set(body.subject_uid, {
            subject_uid: body.subject_uid,
            subject_kind: body.subject_kind || "human",
            role: body.role,
          });
          return sendJson(200, { ok: true });
        }
      }

      const projActMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/activity$/);
      if (projActMatch && req.method === "GET") {
        const p = projects.get(decodeURIComponent(projActMatch[1]));
        return p ? sendJson(200, { activities: p.activities }) : sendJson(404, { code: "NOT_FOUND" });
      }

      if (url.pathname === "/api/v1/agents/wizard" && req.method === "POST") {
        const auid = `agt_t139_${seq++}`;
        const ttlDays = body.ttl_days ?? 90;
        const ag = {
          agent_uid: auid,
          display_name: body.display_name,
          avatar_color: body.avatar_color || "#2563eb",
          avatar_initials: body.avatar_initials || "AG",
          responsibility: body.responsibility,
          owner_user_uid: body.owner_user_uid,
          owner_username: users.get(body.owner_user_uid)?.username || "admin",
          status: "active",
          locale: body.locale || "en",
          web_login_enabled: Boolean(body.web_login_enabled),
          web_username: null,
          rest_enabled: Boolean(body.rest_enabled),
          mcp_enabled: Boolean(body.mcp_enabled),
          can_create_project: Boolean(body.can_create_project),
          default_ttl_days: ttlDays,
          approval_policy: body.approval_policy || "preview",
          quota_rpm: body.quota_rpm || 60,
          quota_daily_calls: body.quota_daily_calls || 10000,
          last_used_at_ms: null,
          created_at_ms: Date.now(),
          updated_at_ms: Date.now(),
          project_grants: (body.project_grants || []).map((g) => ({
            ...g,
            project_name: projects.get(g.project_uid)?.name || g.project_uid,
          })),
        };
        agents.set(auid, ag);
        const issued = [];
        if (ag.rest_enabled) issued.push(makeToken(auid, "rest", "initial-rest", ttlDays, origin).once);
        if (ag.mcp_enabled) issued.push(makeToken(auid, "mcp", "initial-mcp", ttlDays, origin).once);
        const detail = buildAgentDetail(ag, origin);
        return sendJson(201, {
          agent: detail,
          issued_tokens_once: issued,
          connection_guide: detail.connection_guide,
        });
      }

      const detailMatch = url.pathname.match(/^\/api\/v1\/agents\/([^/]+)\/detail$/);
      if (detailMatch && req.method === "GET") {
        const ag = agents.get(decodeURIComponent(detailMatch[1]));
        return ag ? sendJson(200, buildAgentDetail(ag, origin)) : sendJson(404, { code: "NOT_FOUND" });
      }

      if (url.pathname === "/api/v1/api-management/overview" && req.method === "GET") {
        return sendJson(200, {
          ...buildGuide(origin, "all"),
          tokens: [...tokensByUid.values()].map(toTokenMeta),
          oauth_delegations: [],
          recent_calls: [],
        });
      }

      const issueTokMatch = url.pathname.match(/^\/api\/v1\/agents\/([^/]+)\/tokens$/);
      if (issueTokMatch && req.method === "POST") {
        const auid = decodeURIComponent(issueTokMatch[1]);
        const ag = agents.get(auid);
        if (!ag) return sendJson(404, { code: "NOT_FOUND" });
        const ttl = body.ttl_days ?? ag.default_ttl_days;
        const { once } = makeToken(auid, body.channel, body.label || "custom", ttl, origin);
        return sendJson(201, once);
      }

      const tokOpMatch = url.pathname.match(/^\/api\/v1\/agents\/([^/]+)\/tokens\/([^/]+)\/(revoke|reissue|rotate)$/);
      if (tokOpMatch && req.method === "POST") {
        const auid = decodeURIComponent(tokOpMatch[1]);
        const tuid = decodeURIComponent(tokOpMatch[2]);
        const op = tokOpMatch[3];
        const tok = tokensByUid.get(tuid);
        if (!tok || tok.agent_uid !== auid) return sendJson(404, { code: "NOT_FOUND" });
        if (op === "revoke") {
          tok.revoked_at_ms = Date.now();
          tok.revoke_reason = body.reason || "manual_single_revoke";
          return sendJson(200, toTokenMeta(tok));
        }
        if (op === "reissue") {
          tok.revoked_at_ms = tok.revoked_at_ms || Date.now();
          tok.revoke_reason = "lost_reissued";
          const ttl = body.ttl_days ?? agents.get(auid).default_ttl_days;
          const { once } = makeToken(auid, tok.channel, "reissued-after-loss", ttl, origin, tuid);
          return sendJson(201, once);
        }
        if (op === "rotate") {
          if (body.revoke_old_immediately !== false) {
            tok.revoked_at_ms = Date.now();
            tok.revoke_reason = "planned_rotation";
          }
          const ttl = body.ttl_days ?? agents.get(auid).default_ttl_days;
          const { once } = makeToken(auid, tok.channel, body.label || "rotated", ttl, origin, tuid);
          return sendJson(201, once);
        }
      }

      const testConnMatch = url.pathname.match(/^\/api\/v1\/agents\/([^/]+)\/test-connection$/);
      if (testConnMatch && req.method === "POST") {
        const auid = decodeURIComponent(testConnMatch[1]);
        const ag = agents.get(auid);
        if (!ag) return sendJson(404, { code: "NOT_FOUND" });
        return sendJson(200, {
          agent_uid: auid,
          overall_ok: ag.status === "active",
          checked_at_ms: Date.now(),
          checks: [{ check: "agent_active", ok: true, detail: "status=active" }],
        });
      }

      const emergMatch = url.pathname.match(/^\/api\/v1\/agents\/([^/]+)\/emergency-revoke$/);
      if (emergMatch && req.method === "POST") {
        const auid = decodeURIComponent(emergMatch[1]);
        const ag = agents.get(auid);
        if (!ag) return sendJson(404, { code: "NOT_FOUND" });
        ag.status = "revoked";
        let count = 0;
        for (const t of tokensByUid.values()) {
          if (t.agent_uid === auid && !t.revoked_at_ms) {
            t.revoked_at_ms = Date.now();
            t.revoke_reason = "emergency_revoke";
            count += 1;
          }
        }
        return sendJson(200, { agent_uid: auid, status: "revoked", revoked_tokens: count, revoked_at_ms: Date.now() });
      }

      const polMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/agent-member-policies$/);
      if (polMatch && req.method === "POST") {
        const puid = decodeURIComponent(polMatch[1]);
        const s = getSession(req);
        const rec = {
          policy_uid: `ampol_mock_${seq++}`,
          project_uid: puid,
          agent_uid: body.agent_uid,
          enabled: body.enabled !== false,
          allowed_user_uids: body.allowed_user_uids || [],
          allowed_roles: body.allowed_roles || ["editor", "viewer"],
          max_members_per_run: body.max_members_per_run || 5,
          max_total_managed: body.max_total_managed || 20,
          created_by_uid: s?.user_uid || "usr_admin",
          created_at_ms: Date.now(),
          updated_at_ms: Date.now(),
        };
        policies.set(`${puid}:${body.agent_uid}`, rec);
        return sendJson(200, rec);
      }

      const decMatch = url.pathname.match(/^\/api\/v1\/projects\/agent-member-changes\/([^/]+)\/decide$/);
      if (decMatch && req.method === "POST") {
        const s = getSession(req);
        const r = memberRequests.get(decodeURIComponent(decMatch[1]));
        if (!r) return sendJson(404, { code: "NOT_FOUND" });
        r.status = body.approve ? "approved" : "rejected";
        r.decided_by_uid = s?.user_uid || "usr_admin";
        r.decided_note = body.note || "";
        r.decided_at_ms = Date.now();
        if (body.approve) {
          const p = projects.get(r.project_uid);
          if (r.action === "add_member") {
            p.members.set(r.target_user_uid, {
              subject_uid: r.target_user_uid,
              subject_kind: "human",
              role: r.target_role,
            });
            p.activities.push({
              activity_uid: `act_${seq++}`,
              action: "project.member_added_by_agent",
              resource_uid: r.target_user_uid,
              summary: `req=${r.request_uid}`,
            });
          } else {
            p.members.delete(r.target_user_uid);
            p.activities.push({
              activity_uid: `act_${seq++}`,
              action: "project.member_removed_by_agent",
              resource_uid: r.target_user_uid,
              summary: `req=${r.request_uid}`,
            });
          }
        }
        return sendJson(200, r);
      }

      // External REST v1 endpoints
      if (url.pathname === "/api/v1/ext/meta" && req.method === "GET") {
        const v = verifyChannelToken(req, "rest");
        if (v.err) return sendJson(v.err, { code: v.code });
        return sendJson(200, { api_version: "1", agent_uid: v.agent.agent_uid, channel: "rest" });
      }

      const extMcMatch = url.pathname.match(/^\/api\/v1\/ext\/projects\/([^/]+)\/member-changes$/);
      if (extMcMatch) {
        const v = verifyChannelToken(req, "rest");
        if (v.err) return sendJson(v.err, { code: v.code });
        const puid = decodeURIComponent(extMcMatch[1]);
        if (req.method === "GET") {
          const items = [...memberRequests.values()].filter(
            (r) => r.project_uid === puid && r.agent_uid === v.agent.agent_uid,
          );
          return sendJson(200, { items });
        }
        if (req.method === "POST") {
          const out = evaluateMemberChange(v.agent.agent_uid, puid, "rest", body);
          return sendJson(out.status, out.body);
        }
      }

      // Remote MCP endpoint
      if (url.pathname === "/mcp" && req.method === "POST") {
        const v = verifyChannelToken(req, "mcp");
        if (v.err) return sendJson(v.err, { code: v.code });
        if (body.method === "initialize") {
          return sendJson(
            200,
            { jsonrpc: "2.0", id: body.id, result: { protocolVersion: "2025-11-25", capabilities: { tools: {} } } },
            { "Mcp-Session-Id": `mcps_t139_${seq++}` },
          );
        }
        if (body.method === "notifications/initialized") {
          res.writeHead(202);
          res.end();
          return;
        }
        if (body.method === "tools/list") {
          return sendJson(200, {
            jsonrpc: "2.0",
            id: body.id,
            result: {
              tools: [
                { name: "nookrel.projects.list", description: "List projects", inputSchema: { type: "object" } },
                { name: "nookrel.projects.members.request_change", description: "Request member change", inputSchema: { type: "object" } },
                { name: "nookrel.projects.members.list_changes", description: "List member changes", inputSchema: { type: "object" } },
              ],
            },
          });
        }
        if (body.method === "tools/call") {
          const name = body.params?.name;
          const args = body.params?.arguments || {};
          const okWrap = (data) =>
            sendJson(200, {
              jsonrpc: "2.0",
              id: body.id,
              result: {
                isError: false,
                structuredContent: { tool: name, channel: "mcp", data },
                content: [{ type: "text", text: JSON.stringify({ tool: name, channel: "mcp", data }) }],
              },
            });
          const errWrap = (err) =>
            sendJson(200, {
              jsonrpc: "2.0",
              id: body.id,
              result: { isError: true, structuredContent: err, content: [{ type: "text", text: JSON.stringify(err) }] },
            });

          if (name === "nookrel.projects.list") {
            const items = (v.agent.project_grants || []).map((g) => ({
              project_uid: g.project_uid,
              name: g.project_name,
            }));
            return okWrap({ items });
          }
          if (name === "nookrel.projects.members.request_change") {
            const out = evaluateMemberChange(v.agent.agent_uid, args.project_uid, "mcp", args);
            return out.status >= 400 ? errWrap(out.body) : okWrap(out.body);
          }
          if (name === "nookrel.projects.members.list_changes") {
            const items = [...memberRequests.values()].filter(
              (r) => r.project_uid === args.project_uid && r.agent_uid === v.agent.agent_uid,
            );
            return okWrap({ items });
          }
          return errWrap({ code: "UNKNOWN_TOOL" });
        }
      }

      sendJson(404, { code: "NOT_FOUND", path: url.pathname });
    });
  });

  const FETCH_BAD_PORTS = new Set([1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6697, 10080]);
  return new Promise((resolve) => {
    const tryListen = () => {
      server.listen(0, "127.0.0.1", () => {
        const addr = server.address();
        if (FETCH_BAD_PORTS.has(addr.port)) {
          server.close(() => tryListen());
          return;
        }
        resolve({ server, baseUrl: `http://127.0.0.1:${addr.port}` });
      });
    };
    tryListen();
  });
}

test("nk-mcp-client T139 CLI flag parser & secret redaction contract", () => {
  const parsed = parseCliArgs([
    "--base-url",
    "http://127.0.0.1:19090",
    "--verify-t139",
    "--use-sdk",
    "--init-token",
    "mock-init-token-val",
    "--username",
    "admin_t139",
    "--password",
    "mock-pass-placeholder",
  ]);
  assert.equal(parsed.baseUrl, "http://127.0.0.1:19090");
  assert.equal(parsed.verifyT139, true);
  assert.equal(parsed.useSdk, true);
  assert.equal(parsed.initToken, "mock-init-token-val");
  assert.equal(parsed.username, "admin_t139");
  assert.equal(parsed.password, "mock-pass-placeholder");

  const fakeRestRaw = `nka_rest_${"ab12".repeat(12)}`;
  const fakeMcpRaw = `nka_mcp_${"cd34".repeat(12)}`;
  const cleanSummary = {
    ok: true,
    rest: redactSecret(fakeRestRaw),
    mcp: redactSecret(fakeMcpRaw),
  };
  assert.equal(assertOutputSecretsRedacted(cleanSummary, [fakeRestRaw, fakeMcpRaw]).clean, true);

  assert.throws(
    () => assertOutputSecretsRedacted({ ok: true, leaked: fakeRestRaw }, [fakeRestRaw]),
    /Secret redaction violation/,
  );
  assert.throws(
    () => assertOutputSecretsRedacted({ ok: true, leaked: fakeMcpRaw }, []),
    /Secret redaction violation/,
  );
});

test("nk-mcp-client verifies full T139 live Agent Mgmt, single-channel revoke, reissue, rotate, allowlist & emergency-revoke contract", async () => {
  const env = await startMockT139Server();
  const mockInitToken = "t139-mock-init-token-012345";
  const mockAdminPass = "T139MockAdminPass!99";
  try {
    const summary = await verifyT139({
      baseUrl: env.baseUrl,
      initToken: mockInitToken,
      username: "root_admin_mock",
      password: mockAdminPass,
      useSdk: false,
    });
    assert.equal(summary.ok, true);
    assert.ok(summary.total_checks >= 30, `expected >=30 T139 checks, got ${summary.total_checks}`);
    const serialized = JSON.stringify(summary);
    assert.equal(serialized.includes(mockInitToken), false);
    assert.equal(serialized.includes(mockAdminPass), false);
    assert.equal(/\bnka_(?:rest|mcp)_[A-Za-z0-9_-]{16,}\b/.test(serialized), false);
    assert.ok(summary.tokens_redacted.rest_initial.includes("***"));
    assert.ok(summary.tokens_redacted.mcp_rotated.includes("***"));
  } finally {
    await new Promise((r) => env.server.close(r));
  }
});

function startMockT140Server() {
  let initialized = false;
  let seq = 1;
  const users = new Map();
  const sessions = new Map();
  const projects = new Map();
  const agents = new Map(); // agent_uid -> { ..., grantsByProject: Map<puid, string[]>, last_used_at_ms }
  const tokensByRaw = new Map(); // raw -> { agent_uid, channel }
  const dispatches = new Map(); // task_uid -> dispatchRec
  let rateRemaining = 120;

  function reclaimExpired(now) {
    let count = 0;
    for (const d of dispatches.values()) {
      if (
        !d.is_cancelled &&
        (d.execution_state === "claimed" || d.execution_state === "running") &&
        d.lease_expires_at_ms !== null &&
        d.lease_expires_at_ms <= now
      ) {
        d.execution_state = "waiting_pickup";
        d.lease_generation += 1;
        d.lease_token_hash = null;
        d.lease_channel = null;
        d.lease_holder_id = null;
        d.lease_expires_at_ms = null;
        d.updated_at_ms = now;
        count += 1;
      }
    }
    return count;
  }

  function hashLease(tok) {
    return crypto.createHash("sha256").update(tok).digest("base64url");
  }

  function getSession(req) {
    const cookie = String(req.headers.cookie || "");
    const m = cookie.match(/nookrel_session=([^;]+)/);
    return m ? sessions.get(m[1]) || null : null;
  }

  function verifyChannel(req, expected) {
    const auth = String(req.headers.authorization || "");
    if (!auth.startsWith("Bearer ")) return { err: 401, code: "UNAUTHORIZED" };
    const raw = auth.slice("Bearer ".length).trim();
    const rec = tokensByRaw.get(raw);
    if (!rec) return { err: 401, code: "UNAUTHORIZED" };
    if (rec.channel !== expected) return { err: 403, code: "CHANNEL_MISMATCH" };
    const ag = agents.get(rec.agent_uid);
    if (!ag) return { err: 401, code: "UNAUTHORIZED" };
    ag.last_used_at_ms = Date.now();
    return { agent: ag };
  }

  function computePreflight(puid, body) {
    const ag = agents.get(body.agent_uid);
    if (!ag) return { err: 404, code: "NOT_FOUND" };
    const granted = ag.grantsByProject.get(puid) || [];
    const reqCats = Array.isArray(body.required_categories) && body.required_categories.length > 0
      ? body.required_categories
      : ["tasks"];
    const missing = reqCats.filter((c) => !granted.includes(c));
    const recentlyConnected =
      ag.last_used_at_ms !== null && Date.now() - ag.last_used_at_ms <= 300_000;
    const dedupe = String(body.dedupe_key || "").trim();
    const titleLower = String(body.title || "").trim().toLowerCase();
    const dupes = [...dispatches.values()]
      .filter(
        (d) =>
          d.project_uid === puid &&
          !d.is_cancelled &&
          d.task_status !== "done" &&
          ((dedupe && d.dedupe_key === dedupe) ||
            (d.agent_uid === ag.agent_uid && d.title.trim().toLowerCase() === titleLower)),
      )
      .map((d) => ({
        task_uid: d.task_uid,
        title: d.title,
        status: d.task_status,
        execution_state: d.execution_state,
      }));
    return {
      report: {
        has_min_permissions: missing.length === 0,
        missing_categories: missing,
        recently_connected: recentlyConnected,
        last_connected_at_ms: ag.last_used_at_ms,
        offline_warning: !recentlyConnected,
        duplicate_tasks: dupes,
      },
    };
  }

  function doClaim(agent, channel, puid, tuid, body) {
    const now = Date.now();
    reclaimExpired(now);
    const d = dispatches.get(tuid);
    if (!d || d.project_uid !== puid || d.agent_uid !== agent.agent_uid) {
      return { status: 404, body: { code: "NOT_FOUND" } };
    }
    if (d.is_cancelled || d.execution_state === "cancelled") {
      return { status: 409, body: { code: "TASK_CANCELLED", message: "task is cancelled" } };
    }
    if (d.execution_state !== "waiting_pickup") {
      return { status: 409, body: { code: "LEASE_ALREADY_HELD", message: "lease already held" } };
    }
    const ttlSecs = Math.max(1, Math.min(3600, Number(body.lease_ttl_secs || 60)));
    const leaseToken = `nkl_${crypto.randomBytes(24).toString("hex")}`;
    d.lease_generation += 1;
    d.lease_token_hash = hashLease(leaseToken);
    d.lease_channel = channel;
    d.lease_holder_id = body.holder_id || `${channel}-holder`;
    d.lease_expires_at_ms = now + ttlSecs * 1000;
    d.execution_state = "claimed";
    d.task_status = "in_progress";
    d.updated_at_ms = now;
    return {
      status: 200,
      body: {
        dispatch_uid: d.dispatch_uid,
        task_uid: d.task_uid,
        project_uid: d.project_uid,
        agent_uid: d.agent_uid,
        lease_token: leaseToken,
        lease_generation: d.lease_generation,
        lease_expires_at_ms: d.lease_expires_at_ms,
        execution_state: d.execution_state,
        task_status: d.task_status,
        channel,
      },
    };
  }

  function doRenew(agent, channel, puid, tuid, body) {
    const now = Date.now();
    const d = dispatches.get(tuid);
    if (!d || d.project_uid !== puid || d.agent_uid !== agent.agent_uid) {
      return { status: 404, body: { code: "NOT_FOUND" } };
    }
    if (d.is_cancelled || d.execution_state === "cancelled") {
      return { status: 409, body: { code: "TASK_CANCELLED" } };
    }
    const okState = d.execution_state === "claimed" || d.execution_state === "running";
    const okGen = Number(body.lease_generation) === d.lease_generation;
    const okTok = Boolean(body.lease_token) && hashLease(String(body.lease_token)) === d.lease_token_hash;
    const okNotExp = d.lease_expires_at_ms !== null && d.lease_expires_at_ms > now;
    if (!okState || !okGen || !okTok || !okNotExp) {
      return { status: 409, body: { code: "LEASE_EXPIRED_OR_STALE", message: "lease expired or stale" } };
    }
    const ttlSecs = Math.max(1, Math.min(3600, Number(body.lease_ttl_secs || 60)));
    d.lease_expires_at_ms = now + ttlSecs * 1000;
    d.updated_at_ms = now;
    return {
      status: 200,
      body: {
        dispatch_uid: d.dispatch_uid,
        task_uid: d.task_uid,
        project_uid: d.project_uid,
        agent_uid: d.agent_uid,
        lease_generation: d.lease_generation,
        lease_expires_at_ms: d.lease_expires_at_ms,
        execution_state: d.execution_state,
        channel,
      },
    };
  }

  function publicDispatch(d) {
    const { lease_token_hash: _omit, ...rest } = d;
    return rest;
  }

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    const origin = `http://${req.headers.host || "127.0.0.1"}`;
    const sendJson = (status, body, extra = {}) => {
      res.writeHead(status, { "Content-Type": "application/json", ...extra });
      res.end(JSON.stringify(body));
    };

    if (req.method === "DELETE" && url.pathname === "/mcp") {
      res.writeHead(204);
      res.end();
      return;
    }

    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", () => {
      const body = raw.trim() ? JSON.parse(raw) : {};

      if (url.pathname === "/api/v1/auth/status" && req.method === "GET") {
        const s = getSession(req);
        const u = s ? users.get(s.user_uid) : null;
        return sendJson(200, {
          initialized,
          authenticated: Boolean(s),
          csrf_token: s?.csrf || null,
          user: u ? { user_uid: u.user_uid, username: u.username, team_role: u.team_role } : null,
        });
      }

      if (url.pathname === "/api/v1/auth/setup" && req.method === "POST") {
        initialized = true;
        const uid = `usr_root_${seq++}`;
        users.set(uid, {
          user_uid: uid,
          username: body.admin_username,
          password: body.admin_password,
          team_role: "root_admin",
        });
        return sendJson(201, {
          team_uid: "team_t140",
          team_name: body.team_name,
          admin_user_uid: uid,
          admin_username: body.admin_username,
          recovery_credential_once: `nkr_rec_${crypto.randomBytes(12).toString("hex")}`,
          saved_locale: "en",
        });
      }

      if (url.pathname === "/api/v1/auth/login" && req.method === "POST") {
        const u = [...users.values()].find(
          (x) => x.username === body.identifier && x.password === body.password,
        );
        if (!u) return sendJson(401, { code: "INVALID_CREDENTIALS" });
        const sid = `sess_t140_${seq++}`;
        const csrf = `csrf_t140_${seq++}`;
        sessions.set(sid, { user_uid: u.user_uid, csrf });
        return sendJson(
          200,
          {
            session_uid: sid,
            csrf_token: csrf,
            effective_locale: "en",
            user: { user_uid: u.user_uid, username: u.username, team_role: u.team_role },
          },
          { "Set-Cookie": `nookrel_session=${sid}; Path=/; HttpOnly` },
        );
      }

      if (url.pathname === "/api/v1/auth/logout-all" && req.method === "POST") {
        const s = getSession(req);
        if (!s) return sendJson(401, { code: "UNAUTHORIZED" });
        let count = 0;
        for (const [k, v] of [...sessions.entries()]) {
          if (v.user_uid === s.user_uid) {
            sessions.delete(k);
            count += 1;
          }
        }
        return sendJson(200, { ok: true, revoked: count });
      }

      if (url.pathname === "/api/v1/projects" && req.method === "POST") {
        const puid = `prj_t140_${seq++}`;
        projects.set(puid, { project_uid: puid, name: body.name });
        return sendJson(201, { project: { project_uid: puid, name: body.name } });
      }

      if (url.pathname === "/api/v1/agents/wizard" && req.method === "POST") {
        const auid = `agt_t140_${seq++}`;
        const grantsByProject = new Map();
        for (const g of body.project_grants || []) {
          grantsByProject.set(g.project_uid, g.granted_actions || []);
        }
        const ag = {
          agent_uid: auid,
          display_name: body.display_name,
          grantsByProject,
          last_used_at_ms: null,
        };
        agents.set(auid, ag);
        const issued = [];
        if (body.rest_enabled) {
          const tok = `nka_rest_${crypto.randomBytes(16).toString("hex")}`;
          tokensByRaw.set(tok, { agent_uid: auid, channel: "rest" });
          issued.push({ channel: "rest", token_uid: `atok_${seq++}`, raw_token_once: tok, ttl_days: 90 });
        }
        if (body.mcp_enabled) {
          const tok = `nka_mcp_${crypto.randomBytes(16).toString("hex")}`;
          tokensByRaw.set(tok, { agent_uid: auid, channel: "mcp" });
          issued.push({ channel: "mcp", token_uid: `atok_${seq++}`, raw_token_once: tok, ttl_days: 90 });
        }
        return sendJson(201, {
          agent: { agent_uid: auid, display_name: body.display_name },
          issued_tokens_once: issued,
          connection_guide: { rest_base_url: `${origin}/api/v1/ext`, mcp_url: `${origin}/mcp` },
        });
      }

      const preMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/agent-dispatches\/preflight$/);
      if (preMatch && req.method === "POST") {
        const out = computePreflight(decodeURIComponent(preMatch[1]), body);
        return out.err ? sendJson(out.err, { code: out.code }) : sendJson(200, out.report);
      }

      const dispMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/agent-dispatches$/);
      if (dispMatch && req.method === "POST") {
        const puid = decodeURIComponent(dispMatch[1]);
        const s = getSession(req);
        const pre = computePreflight(puid, body);
        if (pre.err) return sendJson(pre.err, { code: pre.code });
        if (!pre.report.has_min_permissions) {
          return sendJson(422, {
            code: "AGENT_MISSING_PERMISSIONS",
            details: { missing_categories: pre.report.missing_categories },
          });
        }
        if (pre.report.duplicate_tasks.length > 0 && !body.confirm_duplicate) {
          return sendJson(409, {
            code: "DUPLICATE_AGENT_TASK",
            details: { duplicate_tasks: pre.report.duplicate_tasks },
          });
        }
        const tuid = `tsk_t140_${seq++}`;
        const duid = `adsp_t140_${seq++}`;
        const now = Date.now();
        const rec = {
          dispatch_uid: duid,
          task_uid: tuid,
          project_uid: puid,
          title: body.title,
          agent_uid: body.agent_uid,
          agent_name: agents.get(body.agent_uid)?.display_name || body.agent_uid,
          assigner_user_uid: s?.user_uid || "usr_root",
          goal: body.goal,
          due_at_ms: body.due_at_ms ?? null,
          allowed_resources: body.allowed_resources || [],
          required_categories: body.required_categories || ["tasks"],
          delivery_requirements: body.delivery_requirements || "",
          dedupe_key: body.dedupe_key || null,
          task_status: "todo",
          is_cancelled: false,
          execution_state: "waiting_pickup",
          lease_generation: 0,
          lease_token_hash: null,
          lease_channel: null,
          lease_holder_id: null,
          lease_expires_at_ms: null,
          remind_count: 0,
          last_reminded_at_ms: null,
          created_at_ms: now,
          updated_at_ms: now,
        };
        dispatches.set(tuid, rec);
        return sendJson(201, publicDispatch(rec));
      }

      const remMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/agent-dispatches\/([^/]+)\/remind$/);
      if (remMatch && req.method === "POST") {
        const d = dispatches.get(decodeURIComponent(remMatch[2]));
        if (!d) return sendJson(404, { code: "NOT_FOUND" });
        if (d.is_cancelled || d.execution_state === "cancelled") {
          return sendJson(409, { code: "TASK_CANCELLED" });
        }
        d.remind_count += 1;
        d.last_reminded_at_ms = Date.now();
        return sendJson(200, publicDispatch(d));
      }

      const cancelMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/tasks\/([^/]+)\/cancel$/);
      if (cancelMatch && req.method === "POST") {
        const d = dispatches.get(decodeURIComponent(cancelMatch[2]));
        if (!d) return sendJson(404, { code: "NOT_FOUND" });
        d.is_cancelled = true;
        d.execution_state = "cancelled";
        d.lease_generation += 1;
        d.lease_token_hash = null;
        return sendJson(200, { task: { task_uid: d.task_uid, is_cancelled: true } });
      }

      // External REST v1
      if (url.pathname === "/api/v1/ext/agent/tasks/poll" && req.method === "GET") {
        const v = verifyChannel(req, "rest");
        if (v.err) return sendJson(v.err, { code: v.code });
        reclaimExpired(Date.now());
        rateRemaining = Math.max(0, rateRemaining - 1);
        const pFilter = url.searchParams.get("project_uid");
        const items = [...dispatches.values()]
          .filter(
            (d) =>
              d.agent_uid === v.agent.agent_uid &&
              !d.is_cancelled &&
              d.execution_state === "waiting_pickup" &&
              (!pFilter || d.project_uid === pFilter),
          )
          .map(publicDispatch);
        return sendJson(
          200,
          { items, poll_after_secs: 5 },
          {
            "X-RateLimit-Limit": "120",
            "X-RateLimit-Remaining": String(rateRemaining),
            "X-RateLimit-Reset": String(Math.floor(Date.now() / 1000) + 60),
          },
        );
      }

      const extClaimMatch = url.pathname.match(/^\/api\/v1\/ext\/projects\/([^/]+)\/tasks\/([^/]+)\/(claim|renew)$/);
      if (extClaimMatch && req.method === "POST") {
        const v = verifyChannel(req, "rest");
        if (v.err) return sendJson(v.err, { code: v.code });
        const puid = decodeURIComponent(extClaimMatch[1]);
        const tuid = decodeURIComponent(extClaimMatch[2]);
        const op = extClaimMatch[3];
        const out =
          op === "claim"
            ? doClaim(v.agent, "rest", puid, tuid, body)
            : doRenew(v.agent, "rest", puid, tuid, body);
        return sendJson(out.status, out.body);
      }

      // Remote MCP
      if (url.pathname === "/mcp" && req.method === "POST") {
        const v = verifyChannel(req, "mcp");
        if (v.err) return sendJson(v.err, { code: v.code });
        if (body.method === "initialize") {
          return sendJson(
            200,
            { jsonrpc: "2.0", id: body.id, result: { protocolVersion: "2025-11-25", capabilities: { tools: {} } } },
            { "Mcp-Session-Id": `mcps_t140_${seq++}` },
          );
        }
        if (body.method === "notifications/initialized") {
          res.writeHead(202);
          res.end();
          return;
        }
        if (body.method === "tools/call") {
          const name = body.params?.name;
          const args = body.params?.arguments || {};
          const okWrap = (data) =>
            sendJson(200, {
              jsonrpc: "2.0",
              id: body.id,
              result: {
                isError: false,
                structuredContent: { tool: name, channel: "mcp", data },
                content: [{ type: "text", text: JSON.stringify({ tool: name, channel: "mcp", data }) }],
              },
            });
          const errWrap = (err) =>
            sendJson(200, {
              jsonrpc: "2.0",
              id: body.id,
              result: { isError: true, structuredContent: err, content: [{ type: "text", text: JSON.stringify(err) }] },
            });

          if (name === "nookrel.agent.tasks.poll") {
            reclaimExpired(Date.now());
            const items = [...dispatches.values()]
              .filter(
                (d) =>
                  d.agent_uid === v.agent.agent_uid &&
                  !d.is_cancelled &&
                  d.execution_state === "waiting_pickup" &&
                  (!args.project_uid || d.project_uid === args.project_uid),
              )
              .map(publicDispatch);
            return okWrap({ items, poll_after_secs: 5 });
          }
          if (name === "nookrel.agent.tasks.claim") {
            const out = doClaim(v.agent, "mcp", args.project_uid, args.task_uid, args);
            return out.status >= 400 ? errWrap(out.body) : okWrap(out.body);
          }
          if (name === "nookrel.agent.tasks.renew") {
            const out = doRenew(v.agent, "mcp", args.project_uid, args.task_uid, args);
            return out.status >= 400 ? errWrap(out.body) : okWrap(out.body);
          }
          return errWrap({ code: "UNKNOWN_TOOL" });
        }
      }

      sendJson(404, { code: "NOT_FOUND", path: url.pathname });
    });
  });

  const FETCH_BAD_PORTS = new Set([1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6697, 10080]);
  return new Promise((resolve) => {
    const tryListen = () => {
      server.listen(0, "127.0.0.1", () => {
        const addr = server.address();
        if (FETCH_BAD_PORTS.has(addr.port)) {
          server.close(() => tryListen());
          return;
        }
        resolve({ server, baseUrl: `http://127.0.0.1:${addr.port}` });
      });
    };
    tryListen();
  });
}

test("nk-mcp-client T140 CLI flag parser & lease_token secret redaction contract", () => {
  const parsed = parseCliArgs([
    "--base-url",
    "http://127.0.0.1:19140",
    "--verify-t140",
    "--use-sdk",
    "--init-token",
    "mock-t140-init-val",
    "--username",
    "admin_t140",
    "--password",
    "mock-t140-pass-placeholder",
  ]);
  assert.equal(parsed.baseUrl, "http://127.0.0.1:19140");
  assert.equal(parsed.verifyT140, true);
  assert.equal(parsed.useSdk, true);
  assert.equal(parsed.initToken, "mock-t140-init-val");
  assert.equal(parsed.username, "admin_t140");
  assert.equal(parsed.password, "mock-t140-pass-placeholder");

  const fakeLeaseRaw = `nkl_${"ef56".repeat(12)}`;
  assert.equal(
    assertOutputSecretsRedacted({ ok: true, lease: redactSecret(fakeLeaseRaw) }, [fakeLeaseRaw]).clean,
    true,
  );
  assert.throws(
    () => assertOutputSecretsRedacted({ ok: true, leaked_lease: fakeLeaseRaw }, []),
    /Secret redaction violation/,
  );
});

test("nk-mcp-client verifies full T140 live Agent Dispatch, concurrent REST vs MCP claim race, renew, expiry reclaim & cancelled guardrails", async () => {
  const env = await startMockT140Server();
  const mockInitToken = "t140-mock-init-token-012345";
  const mockAdminPass = "T140MockAdminPass!99";
  try {
    const summary = await verifyT140({
      baseUrl: env.baseUrl,
      initToken: mockInitToken,
      username: "root_admin_t140",
      password: mockAdminPass,
      leaseTtlSecs: 1,
      leaseWaitMs: 1150,
      useSdk: false,
    });
    assert.equal(summary.ok, true);
    assert.ok(summary.total_checks >= 25, `expected >=25 T140 checks, got ${summary.total_checks}`);
    assert.equal(summary.claim_race.winner_lease_generation, 1);
    assert.ok(summary.claim_race.reclaim_lease_generation >= 2);
    assert.notEqual(summary.claim_race.winner_channel, summary.claim_race.reclaim_channel);
    const serialized = JSON.stringify(summary);
    assert.equal(serialized.includes(mockInitToken), false);
    assert.equal(serialized.includes(mockAdminPass), false);
    assert.equal(/\bnka_(?:rest|mcp)_[A-Za-z0-9_-]{16,}\b/.test(serialized), false);
    assert.equal(/\bnkl_[A-Za-z0-9_-]{16,}\b/.test(serialized), false);
    assert.ok(summary.secrets_redacted.initial_lease_token.includes("***"));
    assert.ok(summary.secrets_redacted.reclaimed_lease_token.includes("***"));
  } finally {
    await new Promise((r) => env.server.close(r));
  }
});

function startMockT141Server() {
  let initialized = false;
  let seq = 1;
  const users = new Map();
  const sessions = new Map();
  const projects = new Map(); // puid -> { project_uid, name, status: "active"|"archived", activities: [] }
  const agents = new Map(); // auid -> { agent_uid, display_name, status: "active"|"revoked", grantsByProject }
  const tokensByRaw = new Map();
  const dispatches = new Map(); // tuid -> rec
  const commentsByTask = new Map(); // tuid -> []
  const notifications = [];

  function sanitize(raw) {
    return String(raw || "")
      .replace(/\bnka_(?:rest|mcp)_[A-Za-z0-9_-]+\b/g, "[REDACTED]")
      .replace(/\bnkl_[A-Za-z0-9_-]+\b/g, "[REDACTED]")
      .slice(0, 500);
  }

  function hashLease(tok) {
    return crypto.createHash("sha256").update(tok).digest("base64url");
  }

  function getSession(req) {
    const cookie = String(req.headers.cookie || "");
    const m = cookie.match(/nookrel_session=([^;]+)/);
    return m ? sessions.get(m[1]) || null : null;
  }

  function verifyChannel(req, expected) {
    const auth = String(req.headers.authorization || "");
    if (!auth.startsWith("Bearer ")) return { err: 401, code: "UNAUTHORIZED" };
    const raw = auth.slice("Bearer ".length).trim();
    const rec = tokensByRaw.get(raw);
    if (!rec) return { err: 401, code: "UNAUTHORIZED" };
    if (rec.channel !== expected) return { err: 403, code: "CHANNEL_MISMATCH" };
    const ag = agents.get(rec.agent_uid);
    if (!ag || ag.status !== "active") return { err: 401, code: "TOKEN_REVOKED" };
    return { agent: ag };
  }

  function reclaimExpired(now) {
    for (const d of dispatches.values()) {
      if (
        !d.is_cancelled &&
        (d.execution_state === "claimed" || d.execution_state === "running") &&
        d.lease_expires_at_ms !== null &&
        d.lease_expires_at_ms <= now
      ) {
        d.execution_state = "waiting_pickup";
        d.lease_generation += 1;
        d.lease_token_hash = null;
        d.lease_expires_at_ms = null;
      }
    }
  }

  function publicDispatch(d) {
    const { lease_token_hash: _omit, ...rest } = d;
    return rest;
  }

  function verifyActiveLease(agent, puid, tuid, leaseTok, leaseGen) {
    const proj = projects.get(puid);
    if (!proj || proj.status !== "active") {
      return { status: 409, body: { code: "ARCHIVED_READ_ONLY" } };
    }
    const d = dispatches.get(tuid);
    if (!d || d.project_uid !== puid) return { status: 404, body: { code: "NOT_FOUND" } };
    if (d.agent_uid !== agent.agent_uid) {
      return { status: 403, body: { code: "FORBIDDEN" } };
    }
    if (d.is_cancelled || d.execution_state === "cancelled") {
      return { status: 409, body: { code: "TASK_CANCELLED" } };
    }
    const now = Date.now();
    const okState = d.execution_state === "claimed" || d.execution_state === "running";
    const okGen = Number(leaseGen) === d.lease_generation;
    const okTok = Boolean(leaseTok) && hashLease(String(leaseTok)) === d.lease_token_hash;
    const okNotExp = d.lease_expires_at_ms !== null && d.lease_expires_at_ms > now;
    if (!okState || !okGen || !okTok || !okNotExp) {
      return { status: 409, body: { code: "LEASE_EXPIRED_OR_STALE" } };
    }
    return { d, proj };
  }

  function doClaim(agent, channel, puid, tuid, body) {
    reclaimExpired(Date.now());
    const proj = projects.get(puid);
    if (!proj || proj.status !== "active") return { status: 409, body: { code: "ARCHIVED_READ_ONLY" } };
    const d = dispatches.get(tuid);
    if (!d || d.project_uid !== puid || d.agent_uid !== agent.agent_uid) {
      return { status: 404, body: { code: "NOT_FOUND" } };
    }
    if (d.execution_state !== "waiting_pickup") {
      return { status: 409, body: { code: "LEASE_ALREADY_HELD" } };
    }
    const ttlSecs = Math.max(1, Math.min(3600, Number(body.lease_ttl_secs || 30)));
    const tok = `nkl_${crypto.randomBytes(24).toString("hex")}`;
    d.lease_generation += 1;
    d.lease_token_hash = hashLease(tok);
    d.lease_expires_at_ms = Date.now() + ttlSecs * 1000;
    d.execution_state = "claimed";
    d.task_status = "in_progress";
    return {
      status: 200,
      body: {
        dispatch_uid: d.dispatch_uid,
        task_uid: d.task_uid,
        project_uid: d.project_uid,
        agent_uid: d.agent_uid,
        lease_token: tok,
        lease_generation: d.lease_generation,
        lease_expires_at_ms: d.lease_expires_at_ms,
        execution_state: d.execution_state,
        task_status: d.task_status,
        channel,
      },
    };
  }

  function doProgress(agent, channel, puid, tuid, body) {
    const chk = verifyActiveLease(agent, puid, tuid, body.lease_token, body.lease_generation);
    if (chk.status) return chk;
    const { d, proj } = chk;
    const clean = sanitize(body.summary);
    d.execution_state = "running";
    d.progress_percent = Math.max(0, Math.min(100, Number(body.percent ?? 0)));
    d.last_progress_summary = clean;
    d.last_progress_at_ms = Date.now();
    const list = commentsByTask.get(tuid) || [];
    list.push({ comment_uid: `cmt_${seq++}`, body: clean });
    commentsByTask.set(tuid, list);
    proj.activities.push({
      activity_uid: `act_${seq++}`,
      action: "agent.dispatch_progress",
      channel,
      summary: clean,
    });
    return { status: 200, body: publicDispatch(d) };
  }

  function doPauseApproval(agent, _channel, puid, tuid, body) {
    const chk = verifyActiveLease(agent, puid, tuid, body.lease_token, body.lease_generation);
    if (chk.status) return chk;
    const { d } = chk;
    d.execution_state = "waiting_approval";
    d.pending_approval_uid = body.approval_uid;
    d.approval_paused_at_ms = Date.now();
    d.lease_token_hash = null;
    d.lease_expires_at_ms = null;
    d.lease_generation += 1;
    return { status: 200, body: publicDispatch(d) };
  }

  function doBlock(agent, _channel, puid, tuid, body) {
    const chk = verifyActiveLease(agent, puid, tuid, body.lease_token, body.lease_generation);
    if (chk.status) return chk;
    const { d } = chk;
    d.execution_state = "blocked";
    d.task_status = "blocked";
    d.blocked_reason = sanitize(body.reason);
    d.blocked_next_step = sanitize(body.next_step || "");
    d.lease_token_hash = null;
    d.lease_expires_at_ms = null;
    d.lease_generation += 1;
    notifications.push({ notif_uid: `ntf_${seq++}`, resource_uid: tuid, title: "Blocked" });
    return { status: 200, body: publicDispatch(d) };
  }

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    const origin = `http://${req.headers.host || "127.0.0.1"}`;
    const sendJson = (status, body, extra = {}) => {
      res.writeHead(status, { "Content-Type": "application/json", ...extra });
      res.end(JSON.stringify(body));
    };

    if (req.method === "DELETE" && url.pathname === "/mcp") {
      res.writeHead(204);
      res.end();
      return;
    }

    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", () => {
      const body = raw.trim() ? JSON.parse(raw) : {};

      if (url.pathname === "/api/v1/auth/status" && req.method === "GET") {
        const s = getSession(req);
        const u = s ? users.get(s.user_uid) : null;
        return sendJson(200, {
          initialized,
          authenticated: Boolean(s),
          csrf_token: s?.csrf || null,
          user: u ? { user_uid: u.user_uid, username: u.username, team_role: u.team_role } : null,
        });
      }

      if (url.pathname === "/api/v1/auth/setup" && req.method === "POST") {
        initialized = true;
        const uid = `usr_root_${seq++}`;
        users.set(uid, {
          user_uid: uid,
          username: body.admin_username,
          password: body.admin_password,
          team_role: "root_admin",
        });
        return sendJson(201, {
          team_uid: "team_t141",
          team_name: body.team_name,
          admin_user_uid: uid,
          admin_username: body.admin_username,
          recovery_credential_once: `nkr_rec_${crypto.randomBytes(12).toString("hex")}`,
          saved_locale: "en",
        });
      }

      if (url.pathname === "/api/v1/auth/login" && req.method === "POST") {
        const u = [...users.values()].find(
          (x) => x.username === body.identifier && x.password === body.password,
        );
        if (!u) return sendJson(401, { code: "INVALID_CREDENTIALS" });
        const sid = `sess_t141_${seq++}`;
        const csrf = `csrf_t141_${seq++}`;
        sessions.set(sid, { user_uid: u.user_uid, csrf });
        return sendJson(
          200,
          {
            session_uid: sid,
            csrf_token: csrf,
            effective_locale: "en",
            user: { user_uid: u.user_uid, username: u.username, team_role: u.team_role },
          },
          { "Set-Cookie": `nookrel_session=${sid}; Path=/; HttpOnly` },
        );
      }

      if (url.pathname === "/api/v1/notifications" && req.method === "GET") {
        return sendJson(200, {
          unread_count: notifications.length,
          latest_seq: notifications.length,
          prefs: {},
          notifications,
        });
      }

      if (url.pathname === "/api/v1/projects" && req.method === "POST") {
        const puid = `prj_t141_${seq++}`;
        projects.set(puid, { project_uid: puid, name: body.name, status: "active", activities: [] });
        return sendJson(201, { project: { project_uid: puid, name: body.name } });
      }

      const archMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/archive$/);
      if (archMatch && req.method === "POST") {
        const p = projects.get(decodeURIComponent(archMatch[1]));
        if (!p) return sendJson(404, { code: "NOT_FOUND" });
        p.status = "archived";
        for (const d of dispatches.values()) {
          if (d.project_uid === p.project_uid) {
            d.lease_token_hash = null;
            d.lease_generation += 1;
          }
        }
        return sendJson(200, { ok: true, paused_jobs: 0 });
      }

      const cmtMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/comments$/);
      if (cmtMatch && req.method === "GET") {
        const rUid = url.searchParams.get("resource_uid") || "";
        return sendJson(200, { comments: commentsByTask.get(rUid) || [] });
      }

      const actMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/activity$/);
      if (actMatch && req.method === "GET") {
        const p = projects.get(decodeURIComponent(actMatch[1]));
        return p ? sendJson(200, { activities: p.activities }) : sendJson(404, { code: "NOT_FOUND" });
      }

      if (url.pathname === "/api/v1/agents/wizard" && req.method === "POST") {
        const auid = `agt_t141_${seq++}`;
        const grantsByProject = new Map();
        for (const g of body.project_grants || []) {
          grantsByProject.set(g.project_uid, g.granted_actions || []);
        }
        agents.set(auid, { agent_uid: auid, display_name: body.display_name, status: "active", grantsByProject });
        const issued = [];
        if (body.rest_enabled) {
          const tok = `nka_rest_${crypto.randomBytes(16).toString("hex")}`;
          tokensByRaw.set(tok, { agent_uid: auid, channel: "rest" });
          issued.push({ channel: "rest", token_uid: `atok_${seq++}`, raw_token_once: tok, ttl_days: 90 });
        }
        if (body.mcp_enabled) {
          const tok = `nka_mcp_${crypto.randomBytes(16).toString("hex")}`;
          tokensByRaw.set(tok, { agent_uid: auid, channel: "mcp" });
          issued.push({ channel: "mcp", token_uid: `atok_${seq++}`, raw_token_once: tok, ttl_days: 90 });
        }
        return sendJson(201, {
          agent: { agent_uid: auid, display_name: body.display_name },
          issued_tokens_once: issued,
          connection_guide: { rest_base_url: `${origin}/api/v1/ext`, mcp_url: `${origin}/mcp` },
        });
      }

      const emergMatch = url.pathname.match(/^\/api\/v1\/agents\/([^/]+)\/emergency-revoke$/);
      if (emergMatch && req.method === "POST") {
        const ag = agents.get(decodeURIComponent(emergMatch[1]));
        if (!ag) return sendJson(404, { code: "NOT_FOUND" });
        ag.status = "revoked";
        return sendJson(200, { agent_uid: ag.agent_uid, status: "revoked" });
      }

      const dispCreateMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/agent-dispatches$/);
      if (dispCreateMatch && req.method === "POST") {
        const puid = decodeURIComponent(dispCreateMatch[1]);
        const tuid = `tsk_t141_${seq++}`;
        const rec = {
          dispatch_uid: `adsp_t141_${seq++}`,
          task_uid: tuid,
          project_uid: puid,
          title: body.title,
          agent_uid: body.agent_uid,
          task_status: "todo",
          is_cancelled: false,
          execution_state: "waiting_pickup",
          lease_generation: 0,
          lease_token_hash: null,
          lease_expires_at_ms: null,
          progress_percent: 0,
          last_progress_summary: "",
          last_progress_at_ms: null,
          blocked_reason: "",
          blocked_next_step: "",
          failure_code: "",
          pending_approval_uid: null,
          approval_paused_at_ms: null,
        };
        dispatches.set(tuid, rec);
        return sendJson(201, publicDispatch(rec));
      }

      const dispOpMatch = url.pathname.match(
        /^\/api\/v1\/projects\/([^/]+)\/agent-dispatches\/([^/]+)\/(approval-outcome|reassign|cancel)$/,
      );
      if (dispOpMatch && req.method === "POST") {
        const tuid = decodeURIComponent(dispOpMatch[2]);
        const op = dispOpMatch[3];
        const d = dispatches.get(tuid);
        if (!d) return sendJson(404, { code: "NOT_FOUND" });
        if (op === "approval-outcome") {
          if (body.approved) {
            d.execution_state = "waiting_pickup";
            d.pending_approval_uid = null;
            d.lease_generation += 1;
          } else {
            d.execution_state = "blocked";
            d.task_status = "blocked";
            d.pending_approval_uid = null;
            d.blocked_reason = sanitize(body.reason || "rejected");
            notifications.push({ notif_uid: `ntf_${seq++}`, resource_uid: tuid, title: "Approval Rejected" });
          }
          return sendJson(200, publicDispatch(d));
        }
        if (op === "reassign") {
          d.lease_token_hash = null;
          d.lease_expires_at_ms = null;
          d.lease_generation += 1;
          if (body.new_assignee_kind === "agent") {
            d.agent_uid = body.new_assignee_uid;
            d.execution_state = "waiting_pickup";
            d.task_status = "todo";
          } else {
            d.execution_state = "reassigned";
          }
          return sendJson(200, publicDispatch(d));
        }
        if (op === "cancel") {
          d.is_cancelled = true;
          d.execution_state = "cancelled";
          d.lease_token_hash = null;
          d.lease_expires_at_ms = null;
          d.lease_generation += 1;
          return sendJson(200, publicDispatch(d));
        }
      }

      // External REST v1
      if (url.pathname === "/api/v1/ext/agent/tasks/poll" && req.method === "GET") {
        const v = verifyChannel(req, "rest");
        if (v.err) return sendJson(v.err, { code: v.code });
        reclaimExpired(Date.now());
        const pFilter = url.searchParams.get("project_uid");
        const items = [...dispatches.values()]
          .filter(
            (d) =>
              d.agent_uid === v.agent.agent_uid &&
              !d.is_cancelled &&
              d.execution_state === "waiting_pickup" &&
              (!pFilter || d.project_uid === pFilter),
          )
          .map(publicDispatch);
        return sendJson(200, { items, poll_after_secs: 5 });
      }

      const extOpMatch = url.pathname.match(
        /^\/api\/v1\/ext\/projects\/([^/]+)\/tasks\/([^/]+)\/(claim|progress|block|pause-approval)$/,
      );
      if (extOpMatch && req.method === "POST") {
        const v = verifyChannel(req, "rest");
        if (v.err) return sendJson(v.err, { code: v.code });
        const puid = decodeURIComponent(extOpMatch[1]);
        const tuid = decodeURIComponent(extOpMatch[2]);
        const op = extOpMatch[3];
        let out;
        if (op === "claim") out = doClaim(v.agent, "rest", puid, tuid, body);
        else if (op === "progress") out = doProgress(v.agent, "rest", puid, tuid, body);
        else if (op === "block") out = doBlock(v.agent, "rest", puid, tuid, body);
        else out = doPauseApproval(v.agent, "rest", puid, tuid, body);
        return sendJson(out.status, out.body);
      }

      // Remote MCP
      if (url.pathname === "/mcp" && req.method === "POST") {
        const v = verifyChannel(req, "mcp");
        if (v.err) return sendJson(v.err, { code: v.code });
        if (body.method === "initialize") {
          return sendJson(
            200,
            { jsonrpc: "2.0", id: body.id, result: { protocolVersion: "2025-11-25", capabilities: { tools: {} } } },
            { "Mcp-Session-Id": `mcps_t141_${seq++}` },
          );
        }
        if (body.method === "notifications/initialized") {
          res.writeHead(202);
          res.end();
          return;
        }
        if (body.method === "tools/call") {
          const name = body.params?.name;
          const args = body.params?.arguments || {};
          const okWrap = (data) =>
            sendJson(200, {
              jsonrpc: "2.0",
              id: body.id,
              result: {
                isError: false,
                structuredContent: { tool: name, channel: "mcp", data },
                content: [{ type: "text", text: JSON.stringify({ tool: name, channel: "mcp", data }) }],
              },
            });
          const errWrap = (err) =>
            sendJson(200, {
              jsonrpc: "2.0",
              id: body.id,
              result: { isError: true, structuredContent: err, content: [{ type: "text", text: JSON.stringify(err) }] },
            });

          if (name === "nookrel.agent.tasks.poll") {
            reclaimExpired(Date.now());
            const items = [...dispatches.values()]
              .filter(
                (d) =>
                  d.agent_uid === v.agent.agent_uid &&
                  !d.is_cancelled &&
                  d.execution_state === "waiting_pickup" &&
                  (!args.project_uid || d.project_uid === args.project_uid),
              )
              .map(publicDispatch);
            return okWrap({ items, poll_after_secs: 5 });
          }
          if (name === "nookrel.agent.tasks.claim") {
            const out = doClaim(v.agent, "mcp", args.project_uid, args.task_uid, args);
            return out.status >= 400 ? errWrap(out.body) : okWrap(out.body);
          }
          if (name === "nookrel.agent.tasks.progress") {
            const out = doProgress(v.agent, "mcp", args.project_uid, args.task_uid, args);
            return out.status >= 400 ? errWrap(out.body) : okWrap(out.body);
          }
          if (name === "nookrel.agent.tasks.pause_approval") {
            const out = doPauseApproval(v.agent, "mcp", args.project_uid, args.task_uid, args);
            return out.status >= 400 ? errWrap(out.body) : okWrap(out.body);
          }
          if (name === "nookrel.agent.tasks.block") {
            const out = doBlock(v.agent, "mcp", args.project_uid, args.task_uid, args);
            return out.status >= 400 ? errWrap(out.body) : okWrap(out.body);
          }
          return errWrap({ code: "UNKNOWN_TOOL" });
        }
      }

      sendJson(404, { code: "NOT_FOUND", path: url.pathname });
    });
  });

  const FETCH_BAD_PORTS = new Set([1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6697, 10080]);
  return new Promise((resolve) => {
    const tryListen = () => {
      server.listen(0, "127.0.0.1", () => {
        const addr = server.address();
        if (FETCH_BAD_PORTS.has(addr.port)) {
          server.close(() => tryListen());
          return;
        }
        resolve({ server, baseUrl: `http://127.0.0.1:${addr.port}` });
      });
    };
    tryListen();
  });
}

test("nk-mcp-client T141 CLI flag parser & lifecycle mock verification across all 5 scenarios", async () => {
  const parsed = parseCliArgs([
    "--base-url",
    "http://127.0.0.1:19141",
    "--verify-t141",
    "--use-sdk",
    "--init-token",
    "mock-t141-init",
  ]);
  assert.equal(parsed.verifyT141, true);
  assert.equal(parsed.useSdk, true);
  assert.equal(parsed.initToken, "mock-t141-init");

  const env = await startMockT141Server();
  const mockInitToken = "t141-mock-init-token-012345";
  const mockAdminPass = "T141MockAdminPass!99";
  try {
    const summary = await verifyT141({
      baseUrl: env.baseUrl,
      initToken: mockInitToken,
      username: "root_admin_t141",
      password: mockAdminPass,
      leaseTtlSecs: 1,
      leaseWaitMs: 1150,
      useSdk: false,
    });
    assert.equal(summary.ok, true);
    assert.ok(summary.total_checks >= 30, `expected >=30 T141 checks, got ${summary.total_checks}`);
    const serialized = JSON.stringify(summary);
    assert.equal(serialized.includes(mockInitToken), false);
    assert.equal(serialized.includes(mockAdminPass), false);
    assert.equal(serialized.includes("SECRET_LEAK_TEST_9999"), false);
    assert.equal(/\bnka_(?:rest|mcp)_[A-Za-z0-9_-]{16,}\b/.test(serialized), false);
    assert.equal(/\bnkl_[A-Za-z0-9_-]{16,}\b/.test(serialized), false);
  } finally {
    await new Promise((r) => env.server.close(r));
  }
});

function startMockT142Server() {
  let initialized = false;
  let seq = 1;
  const users = new Map(); // uid -> { user_uid, username, password, team_role }
  const sessions = new Map(); // sid -> { user_uid, csrf }
  const projects = new Map(); // puid -> { project_uid, name, members: Map<uid, role>, docs: Map<duid, doc>, activities: [] }
  const docsGlobal = new Map(); // doc_uid -> { doc_uid, project_uid, title }
  const agents = new Map(); // auid -> { agent_uid, display_name }
  const tokensByRaw = new Map();
  const dispatches = new Map(); // task_uid -> rec
  const deliveriesByTask = new Map(); // task_uid -> rec[]
  const deliveriesByUid = new Map(); // delivery_uid -> rec

  function hashLease(tok) {
    return crypto.createHash("sha256").update(tok).digest("base64url");
  }

  function getSession(req) {
    const cookie = String(req.headers.cookie || "");
    const m = cookie.match(/nookrel_session=([^;]+)/);
    return m ? sessions.get(m[1]) || null : null;
  }

  function verifyChannel(req, expected) {
    const auth = String(req.headers.authorization || "");
    if (!auth.startsWith("Bearer ")) return { err: 401, code: "UNAUTHORIZED" };
    const raw = auth.slice("Bearer ".length).trim();
    const rec = tokensByRaw.get(raw);
    if (!rec) return { err: 401, code: "UNAUTHORIZED" };
    if (rec.channel !== expected) return { err: 403, code: "CHANNEL_MISMATCH" };
    const ag = agents.get(rec.agent_uid);
    if (!ag) return { err: 401, code: "UNAUTHORIZED" };
    return { agent: ag };
  }

  function reclaimExpired(now) {
    for (const d of dispatches.values()) {
      if (
        (d.execution_state === "claimed" || d.execution_state === "running") &&
        d.lease_expires_at_ms !== null &&
        d.lease_expires_at_ms <= now
      ) {
        d.execution_state = "waiting_pickup";
        d.lease_generation += 1;
        d.lease_token_hash = null;
        d.lease_expires_at_ms = null;
      }
    }
  }

  function canAssignerReview(proj, assignerUid) {
    const u = users.get(assignerUid);
    if (!u) return false;
    if (u.team_role === "root_admin") return true;
    const role = proj.members.get(assignerUid);
    return role === "editor" || role === "project_admin";
  }

  function canActorReview(proj, actorUid, assignerUid) {
    const u = users.get(actorUid);
    if (!u) return false;
    if (u.team_role === "root_admin") return true;
    const role = proj.members.get(actorUid);
    if (role === "project_admin") return true;
    if (actorUid === assignerUid && role === "editor") return true;
    return false;
  }

  function publicDispatch(d) {
    const { lease_token_hash: _omit, ...rest } = d;
    return rest;
  }

  function doClaim(agent, channel, puid, tuid, body) {
    const now = Date.now();
    reclaimExpired(now);
    const d = dispatches.get(tuid);
    if (!d || d.project_uid !== puid || d.agent_uid !== agent.agent_uid) {
      return { status: 404, body: { code: "NOT_FOUND" } };
    }
    if (d.execution_state !== "waiting_pickup") {
      return { status: 409, body: { code: "LEASE_ALREADY_HELD" } };
    }
    const ttlSecs = Math.max(1, Math.min(3600, Number(body.lease_ttl_secs || 30)));
    const tok = `nkl_${crypto.randomBytes(24).toString("hex")}`;
    d.lease_generation += 1;
    d.lease_token_hash = hashLease(tok);
    d.lease_expires_at_ms = now + ttlSecs * 1000;
    d.execution_state = "claimed";
    d.task_status = "in_progress";
    return {
      status: 200,
      body: {
        dispatch_uid: d.dispatch_uid,
        task_uid: d.task_uid,
        project_uid: d.project_uid,
        agent_uid: d.agent_uid,
        lease_token: tok,
        lease_generation: d.lease_generation,
        lease_expires_at_ms: d.lease_expires_at_ms,
        execution_state: d.execution_state,
        task_status: d.task_status,
        channel,
      },
    };
  }

  function doDeliver(agent, channel, puid, tuid, body) {
    const now = Date.now();
    const proj = projects.get(puid);
    const d = dispatches.get(tuid);
    if (!proj || !d || d.project_uid !== puid || d.agent_uid !== agent.agent_uid) {
      return { status: 404, body: { code: "NOT_FOUND" } };
    }
    const okState = d.execution_state === "claimed" || d.execution_state === "running";
    const okGen = Number(body.lease_generation) === d.lease_generation;
    const okTok = Boolean(body.lease_token) && hashLease(String(body.lease_token)) === d.lease_token_hash;
    const okNotExp = d.lease_expires_at_ms !== null && d.lease_expires_at_ms > now;
    if (!okState || !okGen || !okTok || !okNotExp) {
      return { status: 409, body: { code: "LEASE_EXPIRED_OR_STALE" } };
    }
    const links = Array.isArray(body.deliverable_links) ? body.deliverable_links : [];
    const linkChecks = links.map((l) => {
      const exists = l.resource_type === "doc" && proj.docs.has(l.resource_uid);
      return { resource_type: l.resource_type, resource_uid: l.resource_uid, exists };
    });
    const selfOk = body.self_check_passed !== false;
    const verified = links.length > 0 && linkChecks.every((c) => c.exists) && selfOk;
    const list = deliveriesByTask.get(tuid) || [];
    const revNo = list.length + 1;
    const delUid = `adel_t142_${seq++}`;

    // Always release lease on delivery submit
    d.lease_token_hash = null;
    d.lease_expires_at_ms = null;
    d.lease_generation += 1;

    const autoDone = d.allow_auto_complete && verified;
    const delRec = {
      delivery_uid: delUid,
      dispatch_uid: d.dispatch_uid,
      task_uid: tuid,
      project_uid: puid,
      agent_uid: agent.agent_uid,
      revision_no: revNo,
      channel,
      deliverable_links: links,
      change_summary: String(body.change_summary || ""),
      verification_passed: verified,
      verification_report_json: JSON.stringify({ links: linkChecks, self_check_passed: selfOk }),
      status: autoDone ? "auto_completed" : "pending_review",
      effective_reviewer_uid: d.assigner_user_uid,
      reviewer_takeover: !canAssignerReview(proj, d.assigner_user_uid),
      decided_by_uid: null,
      review_feedback: "",
      reviewed_at_ms: autoDone ? now : null,
      created_at_ms: now,
    };
    list.push(delRec);
    deliveriesByTask.set(tuid, list);
    deliveriesByUid.set(delUid, delRec);
    d.latest_delivery_uid = delUid;
    d.latest_delivery = delRec;
    d.deliveries_count = list.length;

    if (autoDone) {
      d.execution_state = "completed";
      d.task_status = "done";
      d.progress_percent = 100;
    } else {
      d.execution_state = "pending_review";
      d.task_status = "in_progress";
    }

    proj.activities.push({
      activity_uid: `act_${seq++}`,
      actor_uid: agent.agent_uid,
      actor_kind: "agent",
      channel,
      action: autoDone ? "agent.delivery_auto_completed" : "agent.delivery_submitted",
      resource_uid: tuid,
      summary: delRec.change_summary,
    });

    return { status: 200, body: { dispatch: publicDispatch(d), delivery: delRec } };
  }

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    const origin = `http://${req.headers.host || "127.0.0.1"}`;
    const sendJson = (status, body, extra = {}) => {
      res.writeHead(status, { "Content-Type": "application/json", ...extra });
      res.end(JSON.stringify(body));
    };

    if (req.method === "DELETE" && url.pathname === "/mcp") {
      res.writeHead(204);
      res.end();
      return;
    }

    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", () => {
      const body = raw.trim() ? JSON.parse(raw) : {};

      if (url.pathname === "/api/v1/openapi.json" && req.method === "GET") {
        const paths = {};
        for (const grp of T142_SEVEN_GROUP_PARITY) {
          for (const rp of grp.restPaths) {
            paths[rp] = { get: { summary: grp.group } };
          }
        }
        return sendJson(200, { openapi: "3.1.0", paths });
      }

      if (url.pathname === "/api/v1/auth/status" && req.method === "GET") {
        const s = getSession(req);
        const u = s ? users.get(s.user_uid) : null;
        return sendJson(200, {
          initialized,
          authenticated: Boolean(s),
          csrf_token: s?.csrf || null,
          user: u ? { user_uid: u.user_uid, username: u.username, team_role: u.team_role } : null,
        });
      }

      if (url.pathname === "/api/v1/auth/setup" && req.method === "POST") {
        initialized = true;
        const uid = `usr_root_${seq++}`;
        users.set(uid, {
          user_uid: uid,
          username: body.admin_username,
          password: body.admin_password,
          team_role: "root_admin",
        });
        return sendJson(201, {
          team_uid: "team_t142",
          team_name: body.team_name,
          admin_user_uid: uid,
          admin_username: body.admin_username,
          recovery_credential_once: `nkr_rec_${crypto.randomBytes(12).toString("hex")}`,
          saved_locale: "en",
        });
      }

      if (url.pathname === "/api/v1/auth/login" && req.method === "POST") {
        const u = [...users.values()].find(
          (x) => x.username === body.identifier && x.password === body.password,
        );
        if (!u) return sendJson(401, { code: "INVALID_CREDENTIALS" });
        const sid = `sess_t142_${seq++}`;
        const csrf = `csrf_t142_${seq++}`;
        sessions.set(sid, { user_uid: u.user_uid, csrf });
        return sendJson(
          200,
          {
            session_uid: sid,
            csrf_token: csrf,
            effective_locale: "en",
            user: { user_uid: u.user_uid, username: u.username, team_role: u.team_role },
          },
          { "Set-Cookie": `nookrel_session=${sid}; Path=/; HttpOnly` },
        );
      }

      if (url.pathname === "/api/v1/auth/admin/users" && req.method === "POST") {
        const uid = `usr_t142_${seq++}`;
        users.set(uid, {
          user_uid: uid,
          username: body.username,
          password: body.password,
          team_role: body.team_role || "member",
        });
        return sendJson(201, { user_uid: uid, username: body.username });
      }

      if (url.pathname === "/api/v1/projects" && req.method === "POST") {
        const puid = `prj_t142_${seq++}`;
        projects.set(puid, {
          project_uid: puid,
          name: body.name,
          members: new Map(),
          docs: new Map(),
          activities: [],
        });
        return sendJson(201, { project: { project_uid: puid, name: body.name } });
      }

      const memMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/members$/);
      if (memMatch && req.method === "POST") {
        const p = projects.get(decodeURIComponent(memMatch[1]));
        if (!p) return sendJson(404, { code: "NOT_FOUND" });
        p.members.set(body.subject_uid, body.role);
        return sendJson(200, { ok: true });
      }

      const docCreateMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/docs$/);
      if (docCreateMatch && req.method === "POST") {
        const p = projects.get(decodeURIComponent(docCreateMatch[1]));
        if (!p) return sendJson(404, { code: "NOT_FOUND" });
        const duid = `doc_t142_${seq++}`;
        const doc = { doc_uid: duid, project_uid: p.project_uid, title: body.title };
        p.docs.set(duid, doc);
        docsGlobal.set(duid, doc);
        return sendJson(201, { ok: true, document: doc });
      }

      const docGetMatch = url.pathname.match(/^\/api\/v1\/docs\/([^/]+)$/);
      if (docGetMatch && req.method === "GET") {
        const doc = docsGlobal.get(decodeURIComponent(docGetMatch[1]));
        return doc ? sendJson(200, { ok: true, document: doc }) : sendJson(404, { code: "NOT_FOUND" });
      }

      const actMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/activity$/);
      if (actMatch && req.method === "GET") {
        const p = projects.get(decodeURIComponent(actMatch[1]));
        return p ? sendJson(200, { activities: p.activities }) : sendJson(404, { code: "NOT_FOUND" });
      }

      if (url.pathname === "/api/v1/mine" && req.method === "GET") {
        const s = getSession(req);
        if (!s) return sendJson(401, { code: "UNAUTHORIZED" });
        const pending = [];
        for (const del of deliveriesByUid.values()) {
          if (del.status !== "pending_review") continue;
          const proj = projects.get(del.project_uid);
          const disp = dispatches.get(del.task_uid);
          if (!proj || !disp) continue;
          if (!canActorReview(proj, s.user_uid, disp.assigner_user_uid)) continue;
          const takeover = !canAssignerReview(proj, disp.assigner_user_uid);
          pending.push({
            delivery_uid: del.delivery_uid,
            dispatch_uid: del.dispatch_uid,
            task_uid: del.task_uid,
            task_title: disp.title,
            project_uid: del.project_uid,
            project_name: proj.name,
            agent_uid: del.agent_uid,
            agent_name: agents.get(del.agent_uid)?.display_name || del.agent_uid,
            revision_no: del.revision_no,
            channel: del.channel,
            change_summary: del.change_summary,
            deliverable_links: del.deliverable_links,
            verification_passed: del.verification_passed,
            reviewer_takeover: takeover,
            assigner_user_uid: disp.assigner_user_uid,
            created_at_ms: del.created_at_ms,
          });
        }
        return sendJson(200, { pending_agent_deliveries: pending });
      }

      if (url.pathname === "/api/v1/agents/wizard" && req.method === "POST") {
        const auid = `agt_t142_${seq++}`;
        agents.set(auid, { agent_uid: auid, display_name: body.display_name });
        const issued = [];
        if (body.rest_enabled) {
          const tok = `nka_rest_${crypto.randomBytes(16).toString("hex")}`;
          tokensByRaw.set(tok, { agent_uid: auid, channel: "rest" });
          issued.push({ channel: "rest", token_uid: `atok_${seq++}`, raw_token_once: tok, ttl_days: 90 });
        }
        if (body.mcp_enabled) {
          const tok = `nka_mcp_${crypto.randomBytes(16).toString("hex")}`;
          tokensByRaw.set(tok, { agent_uid: auid, channel: "mcp" });
          issued.push({ channel: "mcp", token_uid: `atok_${seq++}`, raw_token_once: tok, ttl_days: 90 });
        }
        return sendJson(201, {
          agent: { agent_uid: auid, display_name: body.display_name },
          issued_tokens_once: issued,
          connection_guide: { rest_base_url: `${origin}/api/v1/ext`, mcp_url: `${origin}/mcp` },
        });
      }

      const dispCreateMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/agent-dispatches$/);
      if (dispCreateMatch && req.method === "POST") {
        const s = getSession(req);
        const puid = decodeURIComponent(dispCreateMatch[1]);
        const tuid = `tsk_t142_${seq++}`;
        const rec = {
          dispatch_uid: `adsp_t142_${seq++}`,
          task_uid: tuid,
          project_uid: puid,
          title: body.title,
          agent_uid: body.agent_uid,
          assigner_user_uid: s?.user_uid || "usr_root",
          task_status: "todo",
          execution_state: "waiting_pickup",
          lease_generation: 0,
          lease_token_hash: null,
          lease_expires_at_ms: null,
          allow_auto_complete: Boolean(body.allow_auto_complete),
          latest_delivery_uid: null,
          latest_delivery: null,
          deliveries_count: 0,
        };
        dispatches.set(tuid, rec);
        return sendJson(201, publicDispatch(rec));
      }

      const delDecideMatch = url.pathname.match(
        /^\/api\/v1\/projects\/([^/]+)\/agent-dispatches\/([^/]+)\/deliveries\/([^/]+)\/(approve|return)$/,
      );
      if (delDecideMatch && req.method === "POST") {
        const s = getSession(req);
        const puid = decodeURIComponent(delDecideMatch[1]);
        const tuid = decodeURIComponent(delDecideMatch[2]);
        const delUid = decodeURIComponent(delDecideMatch[3]);
        const op = delDecideMatch[4];
        const proj = projects.get(puid);
        const d = dispatches.get(tuid);
        const del = deliveriesByUid.get(delUid);
        if (!proj || !d || !del) return sendJson(404, { code: "NOT_FOUND" });
        if (!s || !canActorReview(proj, s.user_uid, d.assigner_user_uid)) {
          return sendJson(403, { code: "REVIEWER_PERMISSION_REQUIRED" });
        }
        del.decided_by_uid = s.user_uid;
        del.review_feedback = String(body.feedback || "");
        del.reviewed_at_ms = Date.now();
        if (op === "approve") {
          del.status = "approved";
          d.execution_state = "completed";
          d.task_status = "done";
          d.progress_percent = 100;
        } else {
          del.status = "returned";
          d.execution_state = "waiting_pickup";
          d.lease_generation += 1;
          d.task_status = "in_progress";
        }
        return sendJson(200, { dispatch: publicDispatch(d), delivery: del });
      }

      // External REST v1
      if (url.pathname === "/api/v1/ext/agent/tasks/poll" && req.method === "GET") {
        const v = verifyChannel(req, "rest");
        if (v.err) return sendJson(v.err, { code: v.code });
        reclaimExpired(Date.now());
        const pFilter = url.searchParams.get("project_uid");
        const items = [...dispatches.values()]
          .filter(
            (d) =>
              d.agent_uid === v.agent.agent_uid &&
              d.execution_state === "waiting_pickup" &&
              (!pFilter || d.project_uid === pFilter),
          )
          .map(publicDispatch);
        return sendJson(200, { items, poll_after_secs: 5 });
      }

      const extTaskMatch = url.pathname.match(
        /^\/api\/v1\/ext\/projects\/([^/]+)\/tasks\/([^/]+)\/(claim|deliver|deliveries)$/,
      );
      if (extTaskMatch) {
        const v = verifyChannel(req, "rest");
        if (v.err) return sendJson(v.err, { code: v.code });
        const puid = decodeURIComponent(extTaskMatch[1]);
        const tuid = decodeURIComponent(extTaskMatch[2]);
        const op = extTaskMatch[3];
        if (op === "deliveries" && req.method === "GET") {
          return sendJson(200, { items: deliveriesByTask.get(tuid) || [] });
        }
        if (op === "claim" && req.method === "POST") {
          const out = doClaim(v.agent, "rest", puid, tuid, body);
          return sendJson(out.status, out.body);
        }
        if (op === "deliver" && req.method === "POST") {
          const out = doDeliver(v.agent, "rest", puid, tuid, body);
          return sendJson(out.status, out.body);
        }
      }

      // Remote MCP
      if (url.pathname === "/mcp" && req.method === "POST") {
        const v = verifyChannel(req, "mcp");
        if (v.err) return sendJson(v.err, { code: v.code });
        if (body.method === "initialize") {
          return sendJson(
            200,
            { jsonrpc: "2.0", id: body.id, result: { protocolVersion: "2025-11-25", capabilities: { tools: {} } } },
            { "Mcp-Session-Id": `mcps_t142_${seq++}` },
          );
        }
        if (body.method === "notifications/initialized") {
          res.writeHead(202);
          res.end();
          return;
        }
        if (body.method === "tools/list") {
          const tools = [];
          for (const grp of T142_SEVEN_GROUP_PARITY) {
            for (const name of grp.mcpTools) {
              tools.push({ name, description: `Mock ${name}`, inputSchema: { type: "object" } });
            }
          }
          return sendJson(200, { jsonrpc: "2.0", id: body.id, result: { tools } });
        }
        if (body.method === "tools/call") {
          const name = body.params?.name;
          const args = body.params?.arguments || {};
          const okWrap = (data) =>
            sendJson(200, {
              jsonrpc: "2.0",
              id: body.id,
              result: {
                isError: false,
                structuredContent: { tool: name, channel: "mcp", data },
                content: [{ type: "text", text: JSON.stringify({ tool: name, channel: "mcp", data }) }],
              },
            });
          const errWrap = (err) =>
            sendJson(200, {
              jsonrpc: "2.0",
              id: body.id,
              result: { isError: true, structuredContent: err, content: [{ type: "text", text: JSON.stringify(err) }] },
            });

          if (name === "nookrel.agent.tasks.poll") {
            reclaimExpired(Date.now());
            const items = [...dispatches.values()]
              .filter(
                (d) =>
                  d.agent_uid === v.agent.agent_uid &&
                  d.execution_state === "waiting_pickup" &&
                  (!args.project_uid || d.project_uid === args.project_uid),
              )
              .map(publicDispatch);
            return okWrap({ items, poll_after_secs: 5 });
          }
          if (name === "nookrel.agent.tasks.claim") {
            const out = doClaim(v.agent, "mcp", args.project_uid, args.task_uid, args);
            return out.status >= 400 ? errWrap(out.body) : okWrap(out.body);
          }
          if (name === "nookrel.agent.tasks.deliver") {
            const out = doDeliver(v.agent, "mcp", args.project_uid, args.task_uid, args);
            return out.status >= 400 ? errWrap(out.body) : okWrap(out.body);
          }
          if (name === "nookrel.agent.tasks.deliveries.list") {
            return okWrap({ items: deliveriesByTask.get(args.task_uid) || [] });
          }
          return errWrap({ code: "UNKNOWN_TOOL" });
        }
      }

      sendJson(404, { code: "NOT_FOUND", path: url.pathname });
    });
  });

  const FETCH_BAD_PORTS = new Set([1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6697, 10080]);
  return new Promise((resolve) => {
    const tryListen = () => {
      server.listen(0, "127.0.0.1", () => {
        const addr = server.address();
        if (FETCH_BAD_PORTS.has(addr.port)) {
          server.close(() => tryListen());
          return;
        }
        resolve({ server, baseUrl: `http://127.0.0.1:${addr.port}` });
      });
    };
    tryListen();
  });
}

test("nk-mcp-client T142 CLI flag parser & full delivery, readback, return/takeover, auto-complete & 7-group parity contract", async () => {
  assert.equal(T142_SEVEN_GROUP_PARITY.length, 7);
  const parsed = parseCliArgs([
    "--base-url",
    "http://127.0.0.1:19142",
    "--verify-t142",
    "--use-sdk",
    "--init-token",
    "mock-t142-init",
  ]);
  assert.equal(parsed.verifyT142, true);
  assert.equal(parsed.useSdk, true);
  assert.equal(parsed.initToken, "mock-t142-init");

  const env = await startMockT142Server();
  const mockInitToken = "t142-mock-init-token-012345";
  const mockAdminPass = "T142MockAdminPass!99";
  try {
    const summary = await verifyT142({
      baseUrl: env.baseUrl,
      initToken: mockInitToken,
      username: "root_admin_t142",
      password: mockAdminPass,
      leaseTtlSecs: 1,
      leaseWaitMs: 1150,
      useSdk: false,
    });
    assert.equal(summary.ok, true);
    assert.ok(summary.total_checks >= 25, `expected >=25 T142 checks, got ${summary.total_checks}`);
    assert.equal(summary.seven_group_parity.groups_verified, 7);
    const serialized = JSON.stringify(summary);
    assert.equal(serialized.includes(mockInitToken), false);
    assert.equal(serialized.includes(mockAdminPass), false);
    assert.equal(/\bnka_(?:rest|mcp)_[A-Za-z0-9_-]{16,}\b/.test(serialized), false);
    assert.equal(/\bnkl_[A-Za-z0-9_-]{16,}\b/.test(serialized), false);
  } finally {
    await new Promise((r) => env.server.close(r));
  }
});

function startMockT143Server() {
  let initialized = false;
  let seq = 1;
  const users = new Map();
  const sessions = new Map();
  const projects = new Map();
  const agents = new Map();
  const tokensByRaw = new Map();
  const tasks = new Map();
  const webhooks = new Map(); // webhook_uid -> rec (secret kept private)
  const webhookSecrets = new Map(); // webhook_uid -> raw whsec_
  const deliveries = new Map(); // delivery_uid -> rec
  const inboundSources = new Map(); // source_uid -> rec
  const inboundSecrets = new Map(); // source_uid -> raw whsec_
  const inboundEvents = []; // { source_uid, external_event_id, ... }

  function getSession(req) {
    const cookie = String(req.headers.cookie || "");
    const m = cookie.match(/nookrel_session=([^;]+)/);
    return m ? sessions.get(m[1]) || null : null;
  }

  function validateTargetUrl(rawUrl, allowPrivate) {
    let parsed;
    try {
      parsed = new URL(rawUrl);
    } catch {
      return { ok: false, code: "INVALID_TARGET_URL" };
    }
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return { ok: false, code: "OUTBOUND_SCHEME_BLOCKED" };
    }
    const host = parsed.hostname;
    if (host === "169.254.169.254" || host === "169.254.170.2") {
      return { ok: false, code: "OUTBOUND_METADATA_BLOCKED" };
    }
    const isPrivate =
      host === "127.0.0.1" ||
      host === "localhost" ||
      host.startsWith("10.") ||
      host.startsWith("192.168.");
    if (isPrivate && !allowPrivate) {
      return { ok: false, code: "OUTBOUND_PRIVATE_BLOCKED" };
    }
    return { ok: true };
  }

  async function executeDelivery(del) {
    const wh = webhooks.get(del.webhook_uid);
    const secret = webhookSecrets.get(del.webhook_uid);
    const ts = Math.floor(Date.now() / 1000);
    const sig = signWebhookPayload(secret, ts, del.event_id, del.payload_json);
    del.attempt_count += 1;
    del.last_attempt_at_ms = Date.now();
    const ac = new AbortController();
    const timer = setTimeout(() => ac.abort(), wh.timeout_ms);
    try {
      const resp = await fetch(wh.target_url, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "X-Nookrel-Event-Id": del.event_id,
          "X-Nookrel-Timestamp": String(ts),
          "X-Nookrel-Signature": sig,
        },
        body: del.payload_json,
        redirect: "manual",
        signal: ac.signal,
      });
      if (resp.status >= 300 && resp.status < 400) {
        const loc = resp.headers.get("location") || "";
        const v = validateTargetUrl(loc, wh.allow_approved_private);
        if (!v.ok) {
          del.last_http_status = resp.status;
          del.last_error = "OUTBOUND_REDIRECT_BLOCKED";
          del.status = del.attempt_count >= del.max_attempts ? "dead_letter" : "failed";
          return del;
        }
      }
      del.last_http_status = resp.status;
      if (resp.ok) {
        del.status = "delivered";
        del.delivered_at_ms = Date.now();
        del.last_error = "";
      } else {
        del.last_error = `http_${resp.status}`;
        del.status = del.attempt_count >= del.max_attempts ? "dead_letter" : "failed";
      }
    } catch (err) {
      del.last_error = err?.name === "AbortError" ? "timeout" : String(err?.message || err);
      del.status = del.attempt_count >= del.max_attempts ? "dead_letter" : "failed";
    } finally {
      clearTimeout(timer);
    }
    return del;
  }

  async function enqueueAndAttempt(wh, eventType, projectUid, resourceType, resourceUid, agentUid) {
    const delUid = `whdel_mock_${seq++}`;
    const eventId = `whevt_mock_${seq++}`;
    const payload = JSON.stringify({
      event_id: eventId,
      event_type: eventType,
      timestamp_ms: Date.now(),
      project_uid: projectUid,
      resource_type: resourceType,
      resource_uid: resourceUid,
      ...(agentUid ? { agent_uid: agentUid } : {}),
      summary: eventType,
    });
    const del = {
      delivery_uid: delUid,
      webhook_uid: wh.webhook_uid,
      event_id: eventId,
      event_type: eventType,
      project_uid: projectUid,
      resource_type: resourceType,
      resource_uid: resourceUid,
      payload_json: payload,
      status: "pending",
      attempt_count: 0,
      max_attempts: wh.max_retries,
      last_http_status: null,
      last_error: "",
      last_attempt_at_ms: null,
      delivered_at_ms: null,
      created_at_ms: Date.now(),
    };
    deliveries.set(delUid, del);
    await executeDelivery(del);
    return del;
  }

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    const origin = `http://${req.headers.host || "127.0.0.1"}`;
    const sendJson = (status, body, extra = {}) => {
      res.writeHead(status, { "Content-Type": "application/json", ...extra });
      res.end(JSON.stringify(body));
    };

    if (req.method === "DELETE" && url.pathname === "/mcp") {
      res.writeHead(204);
      res.end();
      return;
    }

    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", async () => {
      const body = raw.trim() ? JSON.parse(raw) : {};

      if (url.pathname === "/api/v1/auth/status" && req.method === "GET") {
        const s = getSession(req);
        const u = s ? users.get(s.user_uid) : null;
        return sendJson(200, {
          initialized,
          authenticated: Boolean(s),
          csrf_token: s?.csrf || null,
          user: u ? { user_uid: u.user_uid, username: u.username, team_role: u.team_role } : null,
        });
      }

      if (url.pathname === "/api/v1/auth/setup" && req.method === "POST") {
        initialized = true;
        const uid = `usr_root_${seq++}`;
        users.set(uid, {
          user_uid: uid,
          username: body.admin_username,
          password: body.admin_password,
          team_role: "root_admin",
        });
        return sendJson(201, {
          team_uid: "team_t143",
          team_name: body.team_name,
          admin_user_uid: uid,
          admin_username: body.admin_username,
          recovery_credential_once: `nkr_rec_${crypto.randomBytes(12).toString("hex")}`,
          saved_locale: "en",
        });
      }

      if (url.pathname === "/api/v1/auth/login" && req.method === "POST") {
        const u = [...users.values()].find(
          (x) => x.username === body.identifier && x.password === body.password,
        );
        if (!u) return sendJson(401, { code: "INVALID_CREDENTIALS" });
        const sid = `sess_t143_${seq++}`;
        const csrf = `csrf_t143_${seq++}`;
        sessions.set(sid, { user_uid: u.user_uid, csrf });
        return sendJson(
          200,
          {
            session_uid: sid,
            csrf_token: csrf,
            effective_locale: "en",
            user: { user_uid: u.user_uid, username: u.username, team_role: u.team_role },
          },
          { "Set-Cookie": `nookrel_session=${sid}; Path=/; HttpOnly` },
        );
      }

      if (url.pathname === "/api/v1/projects" && req.method === "POST") {
        const puid = `prj_t143_${seq++}`;
        projects.set(puid, { project_uid: puid, name: body.name });
        return sendJson(201, { project: { project_uid: puid, name: body.name } });
      }

      if (url.pathname === "/api/v1/agents/wizard" && req.method === "POST") {
        const auid = `agt_t143_${seq++}`;
        agents.set(auid, { agent_uid: auid, display_name: body.display_name });
        const issued = [];
        if (body.rest_enabled) {
          const tok = `nka_rest_${crypto.randomBytes(16).toString("hex")}`;
          tokensByRaw.set(tok, { agent_uid: auid, channel: "rest" });
          issued.push({ channel: "rest", token_uid: `atok_${seq++}`, raw_token_once: tok, ttl_days: 90 });
        }
        if (body.mcp_enabled) {
          const tok = `nka_mcp_${crypto.randomBytes(16).toString("hex")}`;
          tokensByRaw.set(tok, { agent_uid: auid, channel: "mcp" });
          issued.push({ channel: "mcp", token_uid: `atok_${seq++}`, raw_token_once: tok, ttl_days: 90 });
        }
        return sendJson(201, {
          agent: { agent_uid: auid, display_name: body.display_name },
          issued_tokens_once: issued,
          connection_guide: { rest_base_url: `${origin}/api/v1/ext`, mcp_url: `${origin}/mcp` },
        });
      }

      if (url.pathname === "/api/v1/webhooks") {
        if (req.method === "GET") {
          return sendJson(200, { webhooks: [...webhooks.values()] });
        }
        if (req.method === "POST") {
          const v = validateTargetUrl(body.target_url, Boolean(body.allow_approved_private));
          if (!v.ok) return sendJson(400, { code: v.code });
          const whUid = `whk_mock_${seq++}`;
          const rawSec = `whsec_${crypto.randomBytes(24).toString("hex")}`;
          const fp = `sha256:${crypto.createHash("sha256").update(rawSec).digest("base64url").slice(0, 12)}`;
          const rec = {
            webhook_uid: whUid,
            project_uid: body.project_uid || null,
            name: body.name,
            target_url: body.target_url,
            allow_approved_private: Boolean(body.allow_approved_private),
            subscribed_events: body.subscribed_events || [],
            secret_fingerprint: fp,
            secret_prefix: `${rawSec.slice(0, 12)}...`,
            enabled: true,
            timeout_ms: body.timeout_ms || 5000,
            max_retries: body.max_retries || 3,
          };
          webhooks.set(whUid, rec);
          webhookSecrets.set(whUid, rawSec);
          return sendJson(201, { webhook: rec, signing_secret_once: rawSec });
        }
      }

      const testDispMatch = url.pathname.match(/^\/api\/v1\/webhooks\/([^/]+)\/test-dispatch$/);
      if (testDispMatch && req.method === "POST") {
        const wh = webhooks.get(decodeURIComponent(testDispMatch[1]));
        if (!wh) return sendJson(404, { code: "NOT_FOUND" });
        const del = await enqueueAndAttempt(wh, "agent_dispatch.created", wh.project_uid, "webhook", wh.webhook_uid, null);
        return sendJson(200, { delivery: del });
      }

      if (url.pathname === "/api/v1/webhooks/deliveries" && req.method === "GET") {
        return sendJson(200, { deliveries: [...deliveries.values()] });
      }

      const resendMatch = url.pathname.match(/^\/api\/v1\/webhooks\/deliveries\/([^/]+)\/resend$/);
      if (resendMatch && req.method === "POST") {
        const del = deliveries.get(decodeURIComponent(resendMatch[1]));
        if (!del) return sendJson(404, { code: "NOT_FOUND" });
        del.max_attempts = Math.max(del.max_attempts, del.attempt_count + 1);
        await executeDelivery(del);
        return sendJson(200, { delivery: del });
      }

      const dispMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/agent-dispatches$/);
      if (dispMatch && req.method === "POST") {
        const puid = decodeURIComponent(dispMatch[1]);
        const tuid = `tsk_t143_${seq++}`;
        const rec = {
          dispatch_uid: `adsp_t143_${seq++}`,
          task_uid: tuid,
          project_uid: puid,
          agent_uid: body.agent_uid,
          title: body.title,
          execution_state: "waiting_pickup",
          task_status: "todo",
          lease_generation: 0,
        };
        tasks.set(tuid, rec);
        for (const wh of webhooks.values()) {
          if (
            wh.enabled &&
            (!wh.project_uid || wh.project_uid === puid) &&
            wh.subscribed_events.includes("agent_dispatch.created")
          ) {
            await enqueueAndAttempt(wh, "agent_dispatch.created", puid, "task", tuid, body.agent_uid);
          }
        }
        return sendJson(201, rec);
      }

      const inbProjMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/inbound-webhooks$/);
      if (inbProjMatch) {
        const puid = decodeURIComponent(inbProjMatch[1]);
        if (req.method === "GET") {
          return sendJson(200, {
            sources: [...inboundSources.values()].filter((s) => s.project_uid === puid),
            events: inboundEvents.filter((e) => e.project_uid === puid),
          });
        }
        if (req.method === "POST") {
          const srcUid = `whin_mock_${seq++}`;
          const rawSec = `whsec_${crypto.randomBytes(24).toString("hex")}`;
          const rec = {
            source_uid: srcUid,
            project_uid: puid,
            name: body.name,
            enabled: true,
            allowed_event_types: body.allowed_event_types || ["*"],
            secret_prefix: `${rawSec.slice(0, 12)}...`,
            secret_fingerprint: `sha256:${crypto.createHash("sha256").update(rawSec).digest("base64url").slice(0, 12)}`,
          };
          inboundSources.set(srcUid, rec);
          inboundSecrets.set(srcUid, rawSec);
          return sendJson(201, { source: rec, signing_secret_once: rawSec });
        }
      }

      const inbRecvMatch = url.pathname.match(/^\/api\/v1\/webhooks\/inbound\/([^/]+)$/);
      if (inbRecvMatch && req.method === "POST") {
        const srcUid = decodeURIComponent(inbRecvMatch[1]);
        const src = inboundSources.get(srcUid);
        const sec = inboundSecrets.get(srcUid);
        if (!src || !sec) return sendJson(404, { code: "NOT_FOUND" });
        const evtId = String(req.headers["x-nookrel-event-id"] || "");
        const ts = String(req.headers["x-nookrel-timestamp"] || "");
        const sig = String(req.headers["x-nookrel-signature"] || "");
        const chk = verifyWebhookSignature(sec, ts, evtId, raw, sig);
        if (!chk.ok) return sendJson(401, { code: chk.reason });
        const existing = inboundEvents.find(
          (e) => e.source_uid === srcUid && e.external_event_id === evtId,
        );
        if (existing) {
          return sendJson(200, { accepted: true, deduplicated: true, inbound_event: existing });
        }
        const ev = {
          inbound_event_uid: `inevt_mock_${seq++}`,
          source_uid: srcUid,
          project_uid: src.project_uid,
          external_event_id: evtId,
          event_type: body.event_type || "unknown",
          status: "registered",
          received_at_ms: Date.now(),
        };
        inboundEvents.push(ev);
        return sendJson(201, { accepted: true, deduplicated: false, inbound_event: ev });
      }

      const extTasksMatch = url.pathname.match(/^\/api\/v1\/ext\/projects\/([^/]+)\/tasks$/);
      if (extTasksMatch && req.method === "GET") {
        const puid = decodeURIComponent(extTasksMatch[1]);
        return sendJson(200, {
          items: [...tasks.values()].filter((t) => t.project_uid === puid),
        });
      }

      if (url.pathname === "/mcp" && req.method === "POST") {
        if (body.method === "initialize") {
          return sendJson(
            200,
            { jsonrpc: "2.0", id: body.id, result: { protocolVersion: "2025-11-25", capabilities: { tools: {} } } },
            { "Mcp-Session-Id": `mcps_t143_${seq++}` },
          );
        }
        if (body.method === "notifications/initialized") {
          res.writeHead(202);
          res.end();
          return;
        }
        if (body.method === "tools/call" && body.params?.name === "nookrel.agent.tasks.claim") {
          const t = tasks.get(body.params.arguments?.task_uid);
          if (!t) return sendJson(200, { jsonrpc: "2.0", id: body.id, result: { isError: true, structuredContent: { code: "NOT_FOUND" } } });
          t.execution_state = "claimed";
          t.task_status = "in_progress";
          t.lease_generation += 1;
          const leaseTok = `nkl_${crypto.randomBytes(24).toString("hex")}`;
          const rec = {
            dispatch_uid: t.dispatch_uid,
            task_uid: t.task_uid,
            project_uid: t.project_uid,
            agent_uid: t.agent_uid,
            lease_token: leaseTok,
            lease_generation: t.lease_generation,
            execution_state: "claimed",
            task_status: "in_progress",
            channel: "mcp",
          };
          return sendJson(200, {
            jsonrpc: "2.0",
            id: body.id,
            result: {
              isError: false,
              structuredContent: { tool: "nookrel.agent.tasks.claim", channel: "mcp", data: rec },
              content: [{ type: "text", text: JSON.stringify({ data: rec }) }],
            },
          });
        }
      }

      sendJson(404, { code: "NOT_FOUND", path: url.pathname });
    });
  });

  const FETCH_BAD_PORTS = new Set([1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6697, 10080]);
  return new Promise((resolve) => {
    const tryListen = () => {
      server.listen(0, "127.0.0.1", () => {
        const addr = server.address();
        if (FETCH_BAD_PORTS.has(addr.port)) {
          server.close(() => tryListen());
          return;
        }
        resolve({ server, baseUrl: `http://127.0.0.1:${addr.port}` });
      });
    };
    tryListen();
  });
}

test("nk-mcp-client T143 CLI flag parser, HMAC-SHA256 webhook signature & whsec redaction contract", () => {
  const parsed = parseCliArgs([
    "--base-url",
    "http://127.0.0.1:19143",
    "--verify-t143",
    "--use-sdk",
    "--webhook-listen-host",
    "0.0.0.0",
    "--webhook-advertise-host",
    "127.0.0.1",
    "--init-token",
    "mock-t143-init",
  ]);
  assert.equal(parsed.verifyT143, true);
  assert.equal(parsed.useSdk, true);
  assert.equal(parsed.webhookListenHost, "0.0.0.0");
  assert.equal(parsed.webhookAdvertiseHost, "127.0.0.1");
  assert.equal(parsed.initToken, "mock-t143-init");

  const fakeWhSec = `whsec_${"12ab".repeat(12)}`;
  const now = 1_750_000_000;
  const sig = signWebhookPayload(fakeWhSec, now, "evt_1", '{"ok":true}');
  assert.equal(verifyWebhookSignature(fakeWhSec, now, "evt_1", '{"ok":true}', sig, now + 10).ok, true);
  assert.equal(verifyWebhookSignature(fakeWhSec, now - 600, "evt_1", '{"ok":true}', sig, now).reason, "WEBHOOK_TIMESTAMP_EXPIRED");
  assert.equal(verifyWebhookSignature(fakeWhSec, now, "evt_1", '{"ok":false}', sig, now).reason, "WEBHOOK_SIGNATURE_INVALID");

  assert.equal(assertOutputSecretsRedacted({ ok: true, wh: redactSecret(fakeWhSec) }, [fakeWhSec]).clean, true);
  assert.throws(
    () => assertOutputSecretsRedacted({ ok: true, leaked: fakeWhSec }, []),
    /Secret redaction violation/,
  );
});

test("nk-mcp-client verifies full T143 EC-19 loopback Webhook receiver/sender, SSRF/redirect/timeout/resend, claim trigger & inbound dedup", async () => {
  const env = await startMockT143Server();
  const mockInitToken = "t143-mock-init-token-012345";
  const mockAdminPass = "T143MockAdminPass!99";
  try {
    const summary = await verifyT143({
      baseUrl: env.baseUrl,
      initToken: mockInitToken,
      username: "root_admin_t143",
      password: mockAdminPass,
      webhookListenHost: "127.0.0.1",
      webhookAdvertiseHost: "127.0.0.1",
      useSdk: false,
    });
    assert.equal(summary.ok, true);
    assert.ok(summary.total_checks >= 18, `expected >=18 T143 checks, got ${summary.total_checks}`);
    const serialized = JSON.stringify(summary);
    assert.equal(serialized.includes(mockInitToken), false);
    assert.equal(serialized.includes(mockAdminPass), false);
    assert.equal(serialized.includes("SECRET_DOC_BODY_DO_NOT_LEAK_T143"), false);
    assert.equal(/\bnka_(?:rest|mcp)_[A-Za-z0-9_-]{16,}\b/.test(serialized), false);
    assert.equal(/\bnkl_[A-Za-z0-9_-]{16,}\b/.test(serialized), false);
    assert.equal(/\bwhsec_[A-Za-z0-9_-]{16,}\b/.test(serialized), false);
  } finally {
    await new Promise((r) => env.server.close(r));
  }
});

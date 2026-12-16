import assert from "node:assert/strict";
import crypto from "node:crypto";
import http from "node:http";
import test from "node:test";
import {
  generatePkcePair,
  NookrelMcpClient,
  parseMcpToolResult,
  parseSseJsonMessages,
  redactSecret,
  T137_ALL_TOOL_NAMES,
  T138_ALL_TOOL_NAMES,
  verifyT135,
  verifyT136,
  verifyT137,
  verifyT138,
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

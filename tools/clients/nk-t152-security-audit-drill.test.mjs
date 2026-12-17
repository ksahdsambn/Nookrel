import assert from "node:assert/strict";
import crypto from "node:crypto";
import http from "node:http";
import test from "node:test";

import {
  T152_ALPHA_CANARIES,
  T152_BETA_BODY_CANARY,
  assertT152ReportClean,
  computeSha256Hex,
  extractLastJsonObject,
  isSearchZeroAndClean,
  parseT152CliArgs,
  runInnerSecurityAudit,
  scanForLeaks,
  verifyWebhookHmac,
} from "./nk-t152-security-audit-drill.mjs";

const FETCH_BAD_PORTS = new Set([
  1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665,
  6666, 6667, 6668, 6669, 6697, 10080,
]);

async function listenSafe(server) {
  for (let attempt = 0; attempt < 20; attempt += 1) {
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const addr = server.address();
    if (!FETCH_BAD_PORTS.has(addr.port)) {
      return `http://127.0.0.1:${addr.port}`;
    }
    await new Promise((resolve) => server.close(resolve));
  }
  throw new Error("Could not bind fetch-safe ephemeral port");
}

function readBodyBytes(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => resolve(Buffer.concat(chunks)));
    req.on("error", reject);
  });
}

function sendJson(res, status, obj, extraHeaders = {}) {
  res.writeHead(status, {
    "Content-Type": "application/json",
    "Cache-Control": "private, no-store, max-age=0",
    ...extraHeaders,
  });
  res.end(JSON.stringify(obj));
}

/**
 * Full in-memory mock Nookrel server implementing Web, REST /api/v1/ext/**, MCP /mcp,
 * OAuth 2.1 + PKCE, AI outbound model calls (real HTTP POST to EC-13 loopback receiver),
 * Webhook dispatch (real HMAC-signed HTTP POST to EC-19 loopback receiver), and
 * sanitized /api/v1/admin/logs + /api/v1/admin/audit endpoints!
 */
async function startMockT152Server() {
  const state = {
    initialized: false,
    users: new Map(),
    sessions: new Map(),
    projects: new Map(),
    members: new Map(), // project_uid -> Map<user_uid, role>
    docs: new Map(),
    tables: new Map(),
    uploads: new Map(),
    files: new Map(),
    agents: new Map(), // agent_uid -> { betaUid, restToken, mcpToken, revoked }
    models: new Map(),
    aiSessions: new Map(),
    webhooks: new Map(),
    oauthClients: new Map(),
    oauthCodes: new Map(),
    oauthTokens: new Map(), // token -> { user_uid, project_uids, revoked }
    seq: 1,
  };
  const nextUid = (p) => `${p}_${state.seq++}`;

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url, "http://127.0.0.1");
    const pathname = url.pathname;
    const method = req.method || "GET";
    const bodyBuf = await readBodyBytes(req);
    const bodyText = bodyBuf.toString("utf8");
    const parseJson = () => (bodyText.trim() ? JSON.parse(bodyText) : {});

    const cookieHdr = req.headers.cookie || "";
    const sessMatch = cookieHdr.match(/nk_sess=([^;\s]+)/);
    const webSess = sessMatch ? state.sessions.get(sessMatch[1]) : null;
    const authHdr = String(req.headers.authorization || "");
    const bearer = authHdr.startsWith("Bearer ") ? authHdr.slice(7).trim() : "";

    if (method === "GET" && pathname === "/api/v1/auth/status") {
      return sendJson(res, 200, { initialized: state.initialized, csrf_token: webSess?.csrf || "" });
    }
    if (method === "POST" && pathname === "/api/v1/auth/setup") {
      const b = parseJson();
      state.initialized = true;
      const uid = nextUid("usr");
      state.users.set(b.admin_username, {
        user_uid: uid,
        username: b.admin_username,
        password: b.admin_password,
        role: "root_admin",
      });
      return sendJson(res, 201, {
        admin_user_uid: uid,
        recovery_credential_once: "RECOV-MOCK-T152-ONCE",
      });
    }
    if (method === "POST" && pathname === "/api/v1/auth/login") {
      const b = parseJson();
      const u = state.users.get(b.identifier);
      if (!u || u.password !== b.password) return sendJson(res, 401, { ok: false });
      const sid = crypto.randomBytes(8).toString("hex");
      const csrf = crypto.randomBytes(8).toString("hex");
      state.sessions.set(sid, { user_uid: u.user_uid, role: u.role, csrf });
      return sendJson(
        res,
        200,
        { ok: true, user_uid: u.user_uid, csrf_token: csrf },
        { "Set-Cookie": `nk_sess=${sid}; Path=/; HttpOnly` },
      );
    }

    // OAuth public endpoints
    if (method === "POST" && pathname === "/oauth/register") {
      const cid = nextUid("cl");
      state.oauthClients.set(cid, parseJson());
      return sendJson(res, 201, { client_id: cid });
    }
    if (method === "POST" && pathname === "/oauth/token") {
      const params = new URLSearchParams(bodyText);
      const code = params.get("code");
      const entry = state.oauthCodes.get(code);
      if (!entry) return sendJson(res, 400, { error: "invalid_grant" });
      const at = `nko_at_${crypto.randomBytes(12).toString("hex")}`;
      state.oauthTokens.set(at, {
        user_uid: entry.user_uid,
        project_uids: entry.project_uids,
        revoked: false,
      });
      return sendJson(res, 200, { access_token: at, token_type: "Bearer", expires_in: 900 });
    }
    if (method === "POST" && pathname === "/oauth/revoke") {
      const params = new URLSearchParams(bodyText);
      const tok = state.oauthTokens.get(params.get("token"));
      if (tok) tok.revoked = true;
      return sendJson(res, 200, { ok: true });
    }

    // External REST /api/v1/ext/** (strictly nka_rest_* ONLY!)
    if (pathname.startsWith("/api/v1/ext/")) {
      const ag = Array.from(state.agents.values()).find(
        (a) => !a.revoked && a.restToken === bearer,
      );
      if (!ag) {
        const isMcp = Array.from(state.agents.values()).some((a) => a.mcpToken === bearer);
        return sendJson(res, isMcp ? 403 : 401, {
          ok: false,
          code: isMcp ? "CHANNEL_MISMATCH" : "UNAUTHORIZED",
        });
      }
      if (pathname === "/api/v1/ext/projects") {
        const p = state.projects.get(ag.betaUid);
        return sendJson(res, 200, { projects: p ? [p] : [] });
      }
      if (pathname === "/api/v1/ext/search") {
        return sendJson(res, 200, { items: [], total: 0 });
      }
      const pm = pathname.match(/^\/api\/v1\/ext\/projects\/([^/]+)/);
      if (pm && pm[1] !== ag.betaUid) {
        return sendJson(res, 403, { ok: false, code: "FORBIDDEN" });
      }
      return sendJson(res, 200, { ok: true });
    }

    // MCP /mcp (strictly nka_mcp_* OR active OAuth nko_at_* ONLY!)
    if (pathname === "/mcp" && method === "POST") {
      const ag = Array.from(state.agents.values()).find(
        (a) => !a.revoked && a.mcpToken === bearer,
      );
      const oa = state.oauthTokens.get(bearer);
      const validOAuth = oa && !oa.revoked;
      if (!ag && !validOAuth) {
        const isRest = Array.from(state.agents.values()).some((a) => a.restToken === bearer);
        return sendJson(res, isRest ? 403 : 401, {
          ok: false,
          code: isRest ? "CHANNEL_MISMATCH" : "UNAUTHORIZED",
        });
      }
      const rpc = parseJson();
      if (rpc.method === "initialize") {
        return sendJson(
          res,
          200,
          { jsonrpc: "2.0", id: rpc.id, result: { protocolVersion: "2025-03-26", capabilities: {} } },
          { "Mcp-Session-Id": "mock-mcp-sess" },
        );
      }
      if (rpc.method === "tools/list") {
        const tools = [
          "nookrel.projects.list",
          "nookrel.projects.get",
          "nookrel.tasks.create",
          "nookrel.docs.versions",
          "nookrel.search.query",
        ].map((name) => ({ name, inputSchema: { type: "object" } }));
        return sendJson(res, 200, { jsonrpc: "2.0", id: rpc.id, result: { tools } });
      }
      if (rpc.method === "tools/call") {
        const { name, arguments: args = {} } = rpc.params || {};
        const allowedProjects = ag ? [ag.betaUid] : oa.project_uids;
        if (name === "nookrel.projects.list") {
          const items = allowedProjects
            .filter((puid) => (ag ? true : state.members.get(puid)?.has(oa.user_uid)))
            .map((puid) => state.projects.get(puid))
            .filter(Boolean);
          return sendJson(res, 200, {
            jsonrpc: "2.0",
            id: rpc.id,
            result: { content: [{ type: "text", text: JSON.stringify({ projects: items }) }] },
          });
        }
        if (name === "nookrel.search.query") {
          return sendJson(res, 200, {
            jsonrpc: "2.0",
            id: rpc.id,
            result: { content: [{ type: "text", text: JSON.stringify({ items: [] }) }] },
          });
        }
        if (name === "nookrel.tasks.create") {
          const role = ag ? "editor" : state.members.get(args.project_uid)?.get(oa.user_uid);
          if (role !== "editor" && role !== "project_admin") {
            return sendJson(res, 200, {
              jsonrpc: "2.0",
              id: rpc.id,
              result: { isError: true, content: [{ type: "text", text: "FORBIDDEN: viewer cannot write" }] },
            });
          }
          return sendJson(res, 200, {
            jsonrpc: "2.0",
            id: rpc.id,
            result: { content: [{ type: "text", text: JSON.stringify({ task_uid: nextUid("tsk") }) }] },
          });
        }
        if (!allowedProjects.includes(args.project_uid)) {
          return sendJson(res, 200, {
            jsonrpc: "2.0",
            id: rpc.id,
            result: { isError: true, content: [{ type: "text", text: "FORBIDDEN: project not granted" }] },
          });
        }
        return sendJson(res, 200, {
          jsonrpc: "2.0",
          id: rpc.id,
          result: { content: [{ type: "text", text: JSON.stringify({ ok: true }) }] },
        });
      }
    }

    // All remaining /api/v1/** routes require Web cookie session!
    if (!webSess) return sendJson(res, 401, { ok: false, code: "UNAUTHORIZED" });

    const isRoot = webSess.role === "root_admin";
    const canAccessProject = (puid, needWrite = false) => {
      if (isRoot) return true;
      const role = state.members.get(puid)?.get(webSess.user_uid);
      if (!role) return false;
      return needWrite ? role === "editor" || role === "project_admin" : true;
    };

    if (method === "POST" && pathname === "/api/v1/auth/admin/users") {
      const b = parseJson();
      const uid = nextUid("usr");
      state.users.set(b.username, {
        user_uid: uid,
        username: b.username,
        password: b.password,
        role: b.team_role || "member",
      });
      return sendJson(res, 201, { user_uid: uid, username: b.username });
    }
    if (method === "POST" && pathname === "/api/v1/projects") {
      const b = parseJson();
      const puid = nextUid("prj");
      state.projects.set(puid, { project_uid: puid, name: b.name });
      state.members.set(puid, new Map([[webSess.user_uid, "project_admin"]]));
      return sendJson(res, 201, { project: { project_uid: puid, name: b.name } });
    }
    if (method === "GET" && pathname === "/api/v1/projects") {
      return sendJson(res, 200, { projects: Array.from(state.projects.values()) });
    }

    let m;
    if (method === "GET" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)$/))) {
      if (!canAccessProject(m[1])) return sendJson(res, 403, { ok: false, code: "FORBIDDEN" });
      return sendJson(res, 200, { project: state.projects.get(m[1]) });
    }
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/members$/))) {
      const b = parseJson();
      state.members.get(m[1]).set(b.subject_uid, b.role);
      return sendJson(res, 200, { ok: true });
    }
    if (
      method === "POST" &&
      (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/members\/remove$/))
    ) {
      const b = parseJson();
      state.members.get(m[1]).delete(b.subject_uid);
      return sendJson(res, 200, { ok: true });
    }
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/tasks$/))) {
      if (!canAccessProject(m[1], true)) return sendJson(res, 403, { ok: false });
      return sendJson(res, 201, { task: { task_uid: nextUid("tsk") } });
    }
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/docs$/))) {
      const docUid = nextUid("doc");
      const blockUid = nextUid("blk");
      state.docs.set(docUid, { doc_uid: docUid, project_uid: m[1] });
      return sendJson(res, 201, {
        ok: true,
        document: { doc_uid: docUid, blocks: [{ block_uid: blockUid }] },
      });
    }
    if (method === "POST" && pathname.match(/^\/api\/v1\/docs\/[^/]+\/lease\/acquire$/)) {
      return sendJson(res, 200, { ok: true, lease: { lease_token: nextUid("ls") } });
    }
    if (method === "POST" && pathname.match(/^\/api\/v1\/docs\/[^/]+\/save$/)) {
      return sendJson(res, 200, { ok: true, receipt: { version_no: 2 } });
    }
    if (method === "POST" && pathname.match(/^\/api\/v1\/docs\/[^/]+\/lease\/release$/)) {
      return sendJson(res, 200, { ok: true });
    }
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/tables$/))) {
      const tid = nextUid("tbl");
      const fid = nextUid("fld");
      state.tables.set(tid, { table_uid: tid });
      return sendJson(res, 201, { table: { table_uid: tid, fields: [{ field_uid: fid, is_primary: true }] } });
    }
    if (method === "POST" && pathname.match(/^\/api\/v1\/projects\/[^/]+\/tables\/[^/]+\/records$/)) {
      return sendJson(res, 201, { record: { record_uid: nextUid("rec") } });
    }
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/uploads$/))) {
      if (!canAccessProject(m[1], true)) return sendJson(res, 403, { ok: false });
      const sid = nextUid("ups");
      state.uploads.set(sid, { project_uid: m[1], bytes: Buffer.alloc(0) });
      return sendJson(res, 201, { session_uid: sid });
    }
    if (
      method === "PUT" &&
      (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/uploads\/([^/]+)\/chunks\/\d+$/))
    ) {
      if (!canAccessProject(m[1], true)) return sendJson(res, 403, { ok: false });
      const u = state.uploads.get(m[2]);
      u.bytes = Buffer.concat([u.bytes, bodyBuf]);
      return sendJson(res, 200, { ok: true });
    }
    if (
      method === "POST" &&
      (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/uploads\/([^/]+)\/complete$/))
    ) {
      if (!canAccessProject(m[1], true)) return sendJson(res, 403, { ok: false });
      const u = state.uploads.get(m[2]);
      const fuid = nextUid("fil");
      state.files.set(fuid, { project_uid: m[1], bytes: u.bytes });
      return sendJson(res, 200, { file_uid: fuid });
    }
    if (
      method === "GET" &&
      (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/files\/([^/]+)\/download$/))
    ) {
      if (!canAccessProject(m[1])) return sendJson(res, 403, { ok: false });
      const f = state.files.get(m[2]);
      res.writeHead(200, { "Content-Type": "application/octet-stream" });
      return res.end(f.bytes);
    }
    if (method === "POST" && pathname === "/api/v1/agents/wizard") {
      const b = parseJson();
      const agentUid = nextUid("agt");
      const restToken = `nka_rest_${crypto.randomBytes(12).toString("hex")}`;
      const mcpToken = `nka_mcp_${crypto.randomBytes(12).toString("hex")}`;
      state.agents.set(agentUid, {
        agent_uid: agentUid,
        betaUid: b.project_grants[0].project_uid,
        restToken,
        mcpToken,
        revoked: false,
      });
      return sendJson(res, 201, {
        agent: { agent_uid: agentUid },
        issued_tokens_once: [
          { channel: "rest", token_uid: nextUid("tok"), raw_token_once: restToken },
          { channel: "mcp", token_uid: nextUid("tok"), raw_token_once: mcpToken },
        ],
      });
    }
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/agents\/([^/]+)\/emergency-revoke$/))) {
      const ag = state.agents.get(m[1]);
      if (ag) ag.revoked = true;
      return sendJson(res, 200, { ok: true });
    }
    if (method === "POST" && pathname === "/api/v1/ai/outbound-targets") {
      return sendJson(res, 201, { target: { target_uid: nextUid("tgt") } });
    }
    if (method === "POST" && pathname === "/api/v1/ai/models") {
      const b = parseJson();
      const muid = nextUid("mdl");
      state.models.set(muid, { model_uid: muid, ...b });
      return sendJson(res, 201, { model: { model_uid: muid } });
    }
    if (method === "PUT" && pathname === "/api/v1/ai/routing") {
      return sendJson(res, 200, { ok: true });
    }
    if (method === "PUT" && pathname.match(/^\/api\/v1\/projects\/[^/]+\/ai-config$/)) {
      return sendJson(res, 200, { ok: true });
    }
    if (method === "POST" && pathname === "/api/v1/ai/sessions") {
      const b = parseJson();
      const suid = nextUid("ais");
      state.aiSessions.set(suid, { session_uid: suid, ...b });
      return sendJson(res, 201, { session: { session_uid: suid } });
    }
    if (method === "POST" && pathname.match(/^\/api\/v1\/ai\/sessions\/[^/]+\/disclosure$/)) {
      return sendJson(res, 200, { disclosure: { ok: true } });
    }
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/ai\/sessions\/([^/]+)\/messages$/))) {
      const s = state.aiSessions.get(m[1]);
      const mdl = state.models.get(s.model_uid);
      const b = parseJson();
      // Perform real HTTP call to EC-13 loopback model receiver (scoped strictly to Beta!)
      await fetch(`${mdl.base_url}/chat/completions`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${mdl.api_key}`,
        },
        body: JSON.stringify({
          model: mdl.model_id,
          stream: true,
          messages: [
            { role: "system", content: `Scoped project=${s.project_uid}` },
            { role: "user", content: b.prompt },
          ],
        }),
      });
      return sendJson(res, 200, { ok: true, assistant_message: { content: "Scoped Beta summary" } });
    }
    if (method === "POST" && pathname === "/api/v1/webhooks") {
      const b = parseJson();
      const wuid = nextUid("whk");
      const sec = `whsec_${crypto.randomBytes(12).toString("hex")}`;
      state.webhooks.set(wuid, { webhook_uid: wuid, target_url: b.target_url, secret: sec });
      return sendJson(res, 201, { webhook: { webhook_uid: wuid }, signing_secret_once: sec });
    }
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/webhooks\/([^/]+)\/test-dispatch$/))) {
      const wh = state.webhooks.get(m[1]);
      const ts = String(Math.floor(Date.now() / 1000));
      const payload = JSON.stringify({ event: "webhook.test", summary: "ok" });
      const sig = crypto.createHmac("sha256", wh.secret).update(`${ts}.${payload}`).digest("hex");
      await fetch(wh.target_url, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "X-Nookrel-Timestamp": ts,
          "X-Nookrel-Signature": `v1=${sig}`,
        },
        body: payload,
      });
      return sendJson(res, 200, { ok: true });
    }
    if (method === "POST" && pathname === "/api/v1/oauth/authorize/decision") {
      const b = parseJson();
      const code = `nko_code_${crypto.randomBytes(8).toString("hex")}`;
      state.oauthCodes.set(code, { user_uid: webSess.user_uid, project_uids: b.project_uids });
      return sendJson(res, 200, { code, redirect_url: `${b.redirect_uri}?code=${code}` });
    }
    if (method === "GET" && pathname === "/api/v1/search") {
      return sendJson(res, 200, { items: [], total: 0 });
    }
    if (method === "GET" && (pathname === "/api/v1/admin/logs" || pathname === "/api/v1/admin/audit")) {
      if (!isRoot) return sendJson(res, 403, { ok: false, code: "FORBIDDEN" });
      return sendJson(res, 200, {
        items: [{ id: "1", message: "sanitized [REDACTED]", sanitized: true }],
        total: 1,
      });
    }

    return sendJson(res, 404, { ok: false, path: pathname, method });
  });

  const baseUrl = await listenSafe(server);
  return { baseUrl, close: () => new Promise((r) => server.close(r)) };
}

test("T152 CLI parser, leak scanner, HMAC verifier & report hygiene contract", () => {
  const cli = parseT152CliArgs([
    "--inner-audit",
    "--use-sdk",
    "--base-url",
    "http://127.0.0.1:8080",
    "--out",
    "audit.json",
  ]);
  assert.equal(cli.innerAudit, true);
  assert.equal(cli.useSdk, true);
  assert.equal(cli.out, "audit.json");
  assert.deepEqual(extractLastJsonObject('prefix\n{"ok":true}\n'), { ok: true });

  // Leak scanner & search result verifier (echoed query OK iff total=0 & hits=[])
  assert.equal(scanForLeaks("clean beta summary", T152_ALPHA_CANARIES).clean, true);
  const leak = scanForLeaks(`oops ${T152_ALPHA_CANARIES[0]}`, T152_ALPHA_CANARIES);
  assert.equal(leak.clean, false);
  assert.equal(leak.hits.length, 1);
  assert.equal(
    isSearchZeroAndClean({ query: T152_ALPHA_CANARIES[1], hits: [], total: 0 }, T152_ALPHA_CANARIES),
    true,
  );
  assert.equal(
    isSearchZeroAndClean(
      { query: T152_ALPHA_CANARIES[1], hits: [{ title: T152_ALPHA_CANARIES[1] }], total: 1 },
      T152_ALPHA_CANARIES,
    ),
    false,
  );

  // HMAC verifier
  const sec = "whsec_test_hmac_key_123456";
  const ts = "1700000000";
  const body = '{"event":"task.created"}';
  const sig = `sha256=${crypto.createHmac("sha256", sec).update(`${ts}.${body}`).digest("hex")}`;
  assert.equal(verifyWebhookHmac(sec, ts, body, sig), true);
  assert.equal(verifyWebhookHmac(sec, ts, body, sig.replace("sha256=", "v1=")), true);
  assert.equal(verifyWebhookHmac(sec, ts, body, "sha256=deadbeef"), false);

  // Hygiene check
  const syntheticPem = ["-----BEGIN", "PRIVATE", "KEY-----"].join(" ");
  const syntheticWinPath = ["C:", "Users", "alice", "key.pem"].join("\\");
  assert.deepEqual(assertT152ReportClean({ ok: true, beta: T152_BETA_BODY_CANARY }, ["SecPass!99"]), {
    clean: true,
  });
  assert.throws(() => assertT152ReportClean({ leak: "SecPass!99" }, ["SecPass!99"]), /tracked_secret/);
  assert.throws(() => assertT152ReportClean({ pem: syntheticPem }), /private_key_pem/);
  assert.throws(
    () => assertT152ReportClean({ tok: "whsec_1234567890abcdef" }),
    /raw_token_leaked/,
  );
  assert.throws(() => assertT152ReportClean({ p: syntheticWinPath }), /local_win_path/);
  assert.equal(computeSha256Hex(Buffer.from("x")).length, 64);
});

test("T152 inner security audit runs full REST, MCP Bearer, MCP OAuth, EC-13, EC-19, revocation & log scrubbing matrix", async () => {
  const mock = await startMockT152Server();
  const initToken = "t152-mock-init-token-xyz";
  const adminPassword = "T152MockAdmin!998877";
  try {
    const report = await runInnerSecurityAudit({
      baseUrl: mock.baseUrl,
      initToken,
      username: "t152_admin",
      password: adminPassword,
      useSdk: false,
    });
    assert.equal(report.ok, true);
    assert.ok(report.total_checks >= 25);
    assert.equal(report.receivers.ec13_model_captures, 1);
    assert.equal(report.receivers.ec13_alpha_canary_leaks, 0);
    assert.equal(report.receivers.ec19_webhook_captures, 1);
    assert.equal(report.receivers.ec19_leak_hits, 0);
    assert.equal(report.receivers.ec19_hmac_verified, true);
    assert.equal(report.admin_scrubbing.logs_secret_hits, 0);
    assert.equal(report.admin_scrubbing.audit_secret_hits, 0);
    assertT152ReportClean(report, [initToken, adminPassword]);
  } finally {
    await mock.close();
  }
});

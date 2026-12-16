#!/usr/bin/env node
/**
 * Nookrel EC-17 Standalone Remote MCP Streamable HTTP Client (T135–T138).
 *
 * Supports:
 * 1. Zero-dependency Node 24 Streamable HTTP (JSON-RPC 2.0 + SSE) client with
 *    custom `Authorization: Bearer <token>` header, `Mcp-Session-Id`,
 *    `MCP-Protocol-Version`, `X-Nookrel-Locale`, `notifications/progress`,
 *    and `notifications/cancelled`.
 * 2. Optional official `@modelcontextprotocol/sdk` (`Client` +
 *    `StreamableHTTPClientTransport`) roundtrip via `--use-sdk` when installed
 *    in an isolated verification container.
 *
 * Zero hardcoded secrets, zero web cookies.
 */

import crypto from "node:crypto";
import fs from "node:fs";
import process from "node:process";
import { pathToFileURL } from "node:url";
import { NookrelRestClient } from "./nk-rest-client.mjs";

export function redactSecret(secret) {
  if (!secret || typeof secret !== "string") return "<none>";
  if (secret.length <= 8) return "***";
  return `${secret.slice(0, 4)}***${secret.slice(-2)}`;
}

/**
 * Parses an SSE text stream into JSON-RPC payloads from `data:` lines.
 * @param {string} rawText
 * @returns {Array<Record<string, unknown>>}
 */
export function parseSseJsonMessages(rawText) {
  const out = [];
  const blocks = String(rawText || "").split(/\r?\n\r?\n/);
  for (const block of blocks) {
    const dataLines = [];
    for (const line of block.split(/\r?\n/)) {
      if (line.startsWith("data:")) {
        dataLines.push(line.slice(5).trimStart());
      }
    }
    if (dataLines.length === 0) continue;
    const joined = dataLines.join("\n").trim();
    if (!joined || joined === "[DONE]") continue;
    try {
      const parsed = JSON.parse(joined);
      if (parsed && typeof parsed === "object") {
        out.push(parsed);
      }
    } catch {
      // ignore non-JSON keepalive comments/events
    }
  }
  return out;
}

export class NookrelMcpClient {
  /**
   * @param {{ baseUrl: string; token?: string; locale?: string; protocolVersion?: string }} opts
   */
  constructor(opts) {
    this.baseUrl = String(opts.baseUrl || "http://127.0.0.1:18080").replace(/\/+$/, "");
    this.endpoint = this.baseUrl.endsWith("/mcp") ? this.baseUrl : `${this.baseUrl}/mcp`;
    this.token = opts.token ?? "";
    this.locale = opts.locale ?? "";
    this.protocolVersion = opts.protocolVersion ?? "";
    this.sessionId = null;
    this._reqSeq = 1;
  }

  nextId() {
    const id = this._reqSeq;
    this._reqSeq += 1;
    return id;
  }

  buildHeaders(opts = {}) {
    const headers = new Headers();
    headers.set("Accept", opts.accept || "application/json, text/event-stream");
    headers.set("Content-Type", "application/json");
    if (opts.rawAuthorization !== undefined) {
      if (opts.rawAuthorization !== null) headers.set("Authorization", opts.rawAuthorization);
    } else {
      const tok = opts.token !== undefined ? opts.token : this.token;
      if (tok) headers.set("Authorization", `Bearer ${tok}`);
    }
    const loc = opts.locale !== undefined ? opts.locale : this.locale;
    if (loc) headers.set("X-Nookrel-Locale", loc);
    const proto = opts.protocolVersion !== undefined ? opts.protocolVersion : this.protocolVersion;
    if (proto) headers.set("MCP-Protocol-Version", proto);
    const sid = opts.sessionId !== undefined ? opts.sessionId : this.sessionId;
    if (sid) headers.set("Mcp-Session-Id", sid);
    if (opts.requestId) headers.set("X-Request-Id", opts.requestId);
    if (opts.extraHeaders) {
      for (const [k, v] of Object.entries(opts.extraHeaders)) {
        headers.set(k, v);
      }
    }
    return headers;
  }

  /**
   * Sends a single JSON-RPC request or notification to `/mcp`.
   */
  async postRpc(payload, opts = {}) {
    const headers = this.buildHeaders(opts);
    const resp = await fetch(this.endpoint, {
      method: "POST",
      headers,
      body: JSON.stringify(payload),
      redirect: "manual",
    });

    const headerObj = {};
    resp.headers.forEach((v, k) => {
      headerObj[k.toLowerCase()] = v;
    });
    if (headerObj["mcp-session-id"] && !opts.preserveSession) {
      this.sessionId = headerObj["mcp-session-id"];
    }

    const text = await resp.text();
    const ct = headerObj["content-type"] || "";
    let json = null;
    let events = [];

    if (ct.includes("text/event-stream")) {
      events = parseSseJsonMessages(text);
      const rpcResp = [...events].reverse().find((ev) => "id" in ev && ("result" in ev || "error" in ev));
      json = rpcResp ?? events[events.length - 1] ?? null;
    } else if (text.trim()) {
      try {
        json = JSON.parse(text);
      } catch {
        json = null;
      }
    }

    return {
      status: resp.status,
      ok: resp.ok,
      headers: headerObj,
      json,
      events,
      text,
    };
  }

  async initialize(clientProtocolVersion = "2026-07-28", opts = {}) {
    const id = this.nextId();
    const res = await this.postRpc(
      {
        jsonrpc: "2.0",
        id,
        method: "initialize",
        params: {
          protocolVersion: clientProtocolVersion,
          capabilities: {},
          clientInfo: { name: "nk-mcp-client", version: "1.0.0" },
        },
      },
      { sessionId: null, protocolVersion: "", ...opts },
    );
    if (res.ok && res.json?.result?.protocolVersion && !this.protocolVersion) {
      this.protocolVersion = String(res.json.result.protocolVersion);
    }
    return res;
  }

  async sendInitialized(opts = {}) {
    return this.postRpc(
      {
        jsonrpc: "2.0",
        method: "notifications/initialized",
        params: {},
      },
      opts,
    );
  }

  async listTools(params = {}, opts = {}) {
    const id = this.nextId();
    return this.postRpc(
      {
        jsonrpc: "2.0",
        id,
        method: "tools/list",
        params,
      },
      opts,
    );
  }

  async callTool(name, args = {}, meta = undefined, opts = {}) {
    const id = opts.rpcId ?? this.nextId();
    const params = { name, arguments: args };
    if (meta && Object.keys(meta).length > 0) {
      params._meta = meta;
    }
    return this.postRpc(
      {
        jsonrpc: "2.0",
        id,
        method: "tools/call",
        params,
      },
      opts,
    );
  }

  async cancelRequest(requestId, reason = "client-cancelled", opts = {}) {
    return this.postRpc(
      {
        jsonrpc: "2.0",
        method: "notifications/cancelled",
        params: { requestId, reason },
      },
      opts,
    );
  }

  async disconnect(opts = {}) {
    const headers = this.buildHeaders(opts);
    headers.delete("Content-Type");
    const resp = await fetch(this.endpoint, {
      method: "DELETE",
      headers,
      redirect: "manual",
    });
    const prev = this.sessionId;
    if (resp.ok || resp.status === 204) {
      this.sessionId = null;
      this.protocolVersion = "";
    }
    return { status: resp.status, ok: resp.ok, closedSessionId: prev };
  }
}

function assertCheck(checks, name, condition, detail) {
  checks.push({ name, ok: Boolean(condition), detail });
  if (!condition) {
    throw new Error(`Check failed [${name}]: ${detail}`);
  }
}

function canonicalJson(val) {
  if (val === null || val === undefined || typeof val !== "object") {
    return JSON.stringify(val);
  }
  if (Array.isArray(val)) {
    return `[${val.map((item) => canonicalJson(item)).join(",")}]`;
  }
  const keys = Object.keys(val).sort();
  return `{${keys.map((k) => `${JSON.stringify(k)}:${canonicalJson(val[k])}`).join(",")}}`;
}

/**
 * Optional verification using the official MIT-licensed `@modelcontextprotocol/sdk`
 * `Client` + `StreamableHTTPClientTransport` when installed in the runtime.
 */
export async function verifyWithOfficialSdk(cfg) {
  const { Client } = await import("@modelcontextprotocol/sdk/client/index.js");
  const { StreamableHTTPClientTransport } = await import(
    "@modelcontextprotocol/sdk/client/streamableHttp.js"
  );
  const endpoint = new URL(
    cfg.baseUrl.endsWith("/mcp") ? cfg.baseUrl : `${cfg.baseUrl.replace(/\/+$/, "")}/mcp`,
  );

  const makeTransport = () =>
    new StreamableHTTPClientTransport(endpoint, {
      requestInit: {
        headers: {
          Authorization: `Bearer ${cfg.token}`,
          "X-Nookrel-Locale": "en",
        },
      },
    });

  const c1 = new Client({ name: "nk-official-sdk-verifier", version: "1.0.0" });
  const t1 = makeTransport();
  await c1.connect(t1);
  const tools1 = await c1.listTools();
  const hasProbe = (tools1?.tools || []).some((t) => t.name === "nookrel.diag.progress_probe");
  const call1 = await c1.callTool({
    name: "nookrel.diag.progress_probe",
    arguments: { steps: 2, step_delay_ms: 10, label: "sdk-probe" },
  });
  await c1.close();

  // Reconnect cleanly on a fresh client/transport
  const c2 = new Client({ name: "nk-official-sdk-verifier", version: "1.0.0" });
  const t2 = makeTransport();
  await c2.connect(t2);
  const tools2 = await c2.listTools();
  await c2.close();

  return {
    sdk_verified: true,
    tools_count_initial: tools1?.tools?.length ?? 0,
    tools_count_reconnect: tools2?.tools?.length ?? 0,
    has_progress_probe: hasProbe,
    call_is_error: Boolean(call1?.isError),
  };
}

/**
 * Generates an RFC 7636 PKCE S256 verifier/challenge pair.
 */
export function generatePkcePair() {
  const codeVerifier = crypto.randomBytes(32).toString("base64url");
  const codeChallenge = crypto.createHash("sha256").update(codeVerifier).digest("base64url");
  return {
    codeVerifier,
    codeChallenge,
    codeChallengeMethod: "S256",
  };
}

async function fetchJsonWithMeta(url, init = {}) {
  const resp = await fetch(url, { redirect: "manual", ...init });
  const headers = {};
  resp.headers.forEach((v, k) => {
    headers[k.toLowerCase()] = v;
  });
  const text = await resp.text();
  let json = null;
  if (text.trim()) {
    try {
      json = JSON.parse(text);
    } catch {
      json = null;
    }
  }
  const setCookies =
    typeof resp.headers.getSetCookie === "function"
      ? resp.headers.getSetCookie()
      : headers["set-cookie"]
        ? [headers["set-cookie"]]
        : [];
  return { status: resp.status, ok: resp.ok, headers, setCookies, json, text };
}

function extractCookieHeader(setCookies) {
  return (setCookies || [])
    .map((c) => String(c).split(";")[0]?.trim())
    .filter(Boolean)
    .join("; ");
}

/**
 * Optional verification using the official MIT-licensed `@modelcontextprotocol/sdk`
 * OAuth discovery helpers + `Client` + `StreamableHTTPClientTransport` with an OAuth 2.1 access token.
 */
export async function verifyWithOfficialSdkOAuth(cfg) {
  const { Client } = await import("@modelcontextprotocol/sdk/client/index.js");
  const { StreamableHTTPClientTransport } = await import(
    "@modelcontextprotocol/sdk/client/streamableHttp.js"
  );
  const authMod = await import("@modelcontextprotocol/sdk/client/auth.js");
  const origin = cfg.baseUrl.replace(/\/+$/, "");
  const mcpUrl = new URL(`${origin}/mcp`);

  let sdkPrmResource = null;
  let sdkAsIssuer = null;
  if (typeof authMod.discoverOAuthProtectedResourceMetadata === "function") {
    const prm = await authMod.discoverOAuthProtectedResourceMetadata(mcpUrl);
    sdkPrmResource = prm?.resource ?? null;
  }
  if (typeof authMod.discoverAuthorizationServerMetadata === "function") {
    const asMeta = await authMod.discoverAuthorizationServerMetadata(new URL(origin));
    sdkAsIssuer = asMeta?.issuer ?? null;
  }

  const client = new Client({ name: "nk-official-sdk-oauth-verifier", version: "1.0.0" });
  const transport = new StreamableHTTPClientTransport(mcpUrl, {
    requestInit: {
      headers: {
        Authorization: `Bearer ${cfg.accessToken}`,
        "X-Nookrel-Locale": "en",
      },
    },
  });
  await client.connect(transport);
  const tools = await client.listTools();
  const hasProbe = (tools?.tools || []).some((t) => t.name === "nookrel.diag.progress_probe");
  const callRes = await client.callTool({
    name: "nookrel.diag.progress_probe",
    arguments: { steps: 2, step_delay_ms: 10, label: "sdk-oauth-probe" },
  });
  await client.close();

  return {
    sdk_oauth_verified: true,
    sdk_prm_resource: sdkPrmResource,
    sdk_as_issuer: sdkAsIssuer,
    tools_count: tools?.tools?.length ?? 0,
    has_progress_probe: hasProbe,
    call_is_error: Boolean(callRes?.isError),
  };
}

/**
 * Runs the full T136 OAuth 2.1 + PKCE + RFC 9728/8414 + Audience + Refresh Rotation/Reuse +
 * Revocation verification suite against a live Nookrel server.
 *
 * Note: Human session cookie is used ONLY to invoke `/api/v1/oauth/authorize/context` and
 * `/api/v1/oauth/authorize/decision` (simulating human consent); ALL `/mcp` requests carry
 * strictly `Authorization: Bearer <nko_at_...>` with zero cookies.
 */
export async function verifyT136(cfg) {
  const baseUrl = String(cfg.baseUrl || "http://127.0.0.1:18080").replace(/\/+$/, "");
  const origin = new URL(baseUrl).origin;
  const expectedResource = `${origin}/mcp`;
  const redirectUri = cfg.redirectUri || "http://127.0.0.1:19999/oauth-cb";
  const scope = cfg.scope || "mcp:read mcp:write";
  const checks = [];

  // 1. Unauthenticated /mcp -> 401 with RFC 9728 WWW-Authenticate
  const unauthMcp = await fetchJsonWithMeta(`${baseUrl}/mcp`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Accept: "application/json, text/event-stream",
    },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list", params: {} }),
  });
  assertCheck(
    checks,
    "t136_mcp_401_www_authenticate_prm",
    unauthMcp.status === 401 &&
      String(unauthMcp.headers["www-authenticate"] || "").includes(
        "/.well-known/oauth-protected-resource",
      ),
    `status=${unauthMcp.status} www-auth=${unauthMcp.headers["www-authenticate"]}`,
  );

  // 2. RFC 9728 Protected Resource Metadata (root + /mcp path-inserted variant)
  const prm = await fetchJsonWithMeta(`${baseUrl}/.well-known/oauth-protected-resource`);
  assertCheck(
    checks,
    "t136_rfc9728_protected_resource_metadata",
    prm.status === 200 &&
      prm.json?.resource === expectedResource &&
      Array.isArray(prm.json?.authorization_servers) &&
      prm.json.authorization_servers.includes(origin) &&
      Array.isArray(prm.json?.bearer_methods_supported) &&
      prm.json.bearer_methods_supported.includes("header"),
    `status=${prm.status} body=${JSON.stringify(prm.json)}`,
  );

  const prmMcp = await fetchJsonWithMeta(`${baseUrl}/.well-known/oauth-protected-resource/mcp`);
  assertCheck(
    checks,
    "t136_rfc9728_mcp_subpath_metadata",
    prmMcp.status === 200 && prmMcp.json?.resource === expectedResource,
    `status=${prmMcp.status} resource=${prmMcp.json?.resource}`,
  );

  // 3. RFC 8414 Authorization Server Metadata
  const asMeta = await fetchJsonWithMeta(`${baseUrl}/.well-known/oauth-authorization-server`);
  const tokenEndpoint = asMeta.json?.token_endpoint || `${baseUrl}/oauth/token`;
  const registrationEndpoint = asMeta.json?.registration_endpoint || `${baseUrl}/oauth/register`;
  const revocationEndpoint = asMeta.json?.revocation_endpoint || `${baseUrl}/oauth/revoke`;
  assertCheck(
    checks,
    "t136_rfc8414_authorization_server_metadata",
    asMeta.status === 200 &&
      asMeta.json?.issuer === origin &&
      asMeta.json?.authorization_endpoint === `${origin}/oauth/authorize` &&
      asMeta.json?.token_endpoint === `${origin}/oauth/token` &&
      Array.isArray(asMeta.json?.code_challenge_methods_supported) &&
      asMeta.json.code_challenge_methods_supported.includes("S256") &&
      Array.isArray(asMeta.json?.grant_types_supported) &&
      asMeta.json.grant_types_supported.includes("authorization_code") &&
      asMeta.json.grant_types_supported.includes("refresh_token") &&
      asMeta.json?.client_id_metadata_document_supported === true,
    `status=${asMeta.status} body=${JSON.stringify(asMeta.json)}`,
  );

  // 4. Register OAuth client (DCR) if clientId not provided
  let clientId = cfg.clientId || "";
  if (!clientId) {
    const regPayload = {
      client_name: cfg.clientName || "nk-mcp-client-t136",
      registration_kind: "dynamic",
      redirect_uris: [redirectUri],
      allowed_scopes: scope.split(/\s+/).filter(Boolean),
      ...(cfg.linkedAgentUid ? { linked_agent_uid: cfg.linkedAgentUid } : {}),
    };
    const regRes = await fetchJsonWithMeta(registrationEndpoint, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: origin },
      body: JSON.stringify(regPayload),
    });
    assertCheck(
      checks,
      "t136_oauth_register_client_201",
      regRes.status === 201 && Boolean(regRes.json?.client_id),
      `status=${regRes.status} body=${regRes.text}`,
    );
    clientId = regRes.json.client_id;
  }

  // 5. Authenticate human delegator session strictly for consent endpoints
  if (!cfg.username || !cfg.password) {
    throw new Error("T136 verification requires human delegator credentials (--username / --password)");
  }
  const loginRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/login`, {
    method: "POST",
    headers: { "Content-Type": "application/json", Origin: origin },
    body: JSON.stringify({ identifier: cfg.username, password: cfg.password }),
  });
  const humanCookie = extractCookieHeader(loginRes.setCookies);
  assertCheck(
    checks,
    "t136_human_delegator_login_200",
    loginRes.status === 200 && Boolean(humanCookie),
    `status=${loginRes.status}`,
  );
  const statusRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/status`, {
    headers: { Cookie: humanCookie },
  });
  const humanCsrf = statusRes.json?.csrf_token || loginRes.json?.csrf_token || "";
  const humanWriteHeaders = {
    "Content-Type": "application/json",
    Origin: origin,
    Cookie: humanCookie,
    "X-CSRF-Token": humanCsrf,
  };

  // Helper to obtain an approved authorization code via human consent
  async function approveConsent({ pkce, state, resource = expectedResource, projectUids }) {
    const ctxQs = new URLSearchParams({
      client_id: clientId,
      redirect_uri: redirectUri,
      response_type: "code",
      scope,
      state,
      code_challenge: pkce.codeChallenge,
      code_challenge_method: "S256",
      resource,
    });
    const ctxRes = await fetchJsonWithMeta(
      `${baseUrl}/api/v1/oauth/authorize/context?${ctxQs.toString()}`,
      { headers: { Cookie: humanCookie } },
    );
    const chosenProjects =
      projectUids ??
      (ctxRes.json?.context?.available_projects || []).map((p) => p.project_uid);
    const decRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/oauth/authorize/decision`, {
      method: "POST",
      headers: humanWriteHeaders,
      body: JSON.stringify({
        client_id: clientId,
        redirect_uri: redirectUri,
        response_type: "code",
        scope,
        state,
        code_challenge: pkce.codeChallenge,
        code_challenge_method: "S256",
        resource,
        project_uids: chosenProjects,
        decision: "approve",
      }),
    });
    return { ctxRes, decRes };
  }

  // 6. Consent context preview + Deny decision
  const pkceDeny = generatePkcePair();
  const stateDeny = `st_deny_${crypto.randomUUID().slice(0, 8)}`;
  const ctxPreview = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/oauth/authorize/context?${new URLSearchParams({
      client_id: clientId,
      redirect_uri: redirectUri,
      response_type: "code",
      scope,
      state: stateDeny,
      code_challenge: pkceDeny.codeChallenge,
      code_challenge_method: "S256",
      resource: expectedResource,
    }).toString()}`,
    { headers: { Cookie: humanCookie } },
  );
  assertCheck(
    checks,
    "t136_authorize_context_bilingual_preview",
    ctxPreview.status === 200 &&
      ctxPreview.json?.context?.identity_mode === "user_delegated" &&
      Array.isArray(ctxPreview.json?.context?.requested_scopes) &&
      ctxPreview.json.context.requested_scopes.length >= 1 &&
      Array.isArray(ctxPreview.json?.context?.risk_notices_zh) &&
      Array.isArray(ctxPreview.json?.context?.risk_notices_en),
    `status=${ctxPreview.status} body=${ctxPreview.text}`,
  );

  const denyRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/oauth/authorize/decision`, {
    method: "POST",
    headers: humanWriteHeaders,
    body: JSON.stringify({
      client_id: clientId,
      redirect_uri: redirectUri,
      response_type: "code",
      scope,
      state: stateDeny,
      code_challenge: pkceDeny.codeChallenge,
      code_challenge_method: "S256",
      resource: expectedResource,
      decision: "deny",
    }),
  });
  assertCheck(
    checks,
    "t136_authorize_deny_access_denied",
    denyRes.status === 200 &&
      String(denyRes.json?.redirect_url || "").includes("error=access_denied") &&
      String(denyRes.json?.redirect_url || "").includes(`state=${stateDeny}`),
    `status=${denyRes.status} body=${denyRes.text}`,
  );

  // 7. Approve -> PKCE negative tests (wrong verifier + wrong redirect_uri) -> valid exchange -> replay denied
  const pkceMain = generatePkcePair();
  const stateMain = `st_main_${crypto.randomUUID().slice(0, 8)}`;
  const { decRes: appMain } = await approveConsent({ pkce: pkceMain, state: stateMain });
  const codeMain = appMain.json?.code || new URL(appMain.json?.redirect_url || "http://x").searchParams.get("code");
  assertCheck(
    checks,
    "t136_authorize_approve_issues_code",
    appMain.status === 200 && Boolean(codeMain) && String(codeMain).startsWith("nko_code_"),
    `status=${appMain.status} code=${redactSecret(codeMain || "")}`,
  );

  const wrongPkceRes = await fetchJsonWithMeta(tokenEndpoint, {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      grant_type: "authorization_code",
      client_id: clientId,
      code: codeMain,
      redirect_uri: redirectUri,
      code_verifier: "wrong-verifier-must-fail-pkce-check-0000000000",
      resource: expectedResource,
    }).toString(),
  });
  assertCheck(
    checks,
    "t136_wrong_pkce_verifier_400",
    wrongPkceRes.status === 400 && wrongPkceRes.json?.error === "invalid_grant",
    `status=${wrongPkceRes.status} error=${wrongPkceRes.json?.error}`,
  );

  const wrongRedirRes = await fetchJsonWithMeta(tokenEndpoint, {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      grant_type: "authorization_code",
      client_id: clientId,
      code: codeMain,
      redirect_uri: `${redirectUri}/mismatch`,
      code_verifier: pkceMain.codeVerifier,
      resource: expectedResource,
    }).toString(),
  });
  assertCheck(
    checks,
    "t136_wrong_redirect_uri_400",
    wrongRedirRes.status === 400 && wrongRedirRes.json?.error === "invalid_grant",
    `status=${wrongRedirRes.status} error=${wrongRedirRes.json?.error}`,
  );

  // Valid exchange (form-urlencoded)
  const tok1Res = await fetchJsonWithMeta(tokenEndpoint, {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      grant_type: "authorization_code",
      client_id: clientId,
      code: codeMain,
      redirect_uri: redirectUri,
      code_verifier: pkceMain.codeVerifier,
      resource: expectedResource,
    }).toString(),
  });
  const at1 = tok1Res.json?.access_token || "";
  const rt1 = tok1Res.json?.refresh_token || "";
  assertCheck(
    checks,
    "t136_code_exchange_200_tokens",
    tok1Res.status === 200 &&
      at1.startsWith("nko_at_") &&
      rt1.startsWith("nko_rt_") &&
      tok1Res.json?.token_type === "Bearer" &&
      tok1Res.json?.identity_mode === "user_delegated",
    `status=${tok1Res.status} mode=${tok1Res.json?.identity_mode}`,
  );

  // Single-use code replay rejected
  const replayCodeRes = await fetchJsonWithMeta(tokenEndpoint, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      grant_type: "authorization_code",
      client_id: clientId,
      code: codeMain,
      redirect_uri: redirectUri,
      code_verifier: pkceMain.codeVerifier,
      resource: expectedResource,
    }),
  });
  assertCheck(
    checks,
    "t136_auth_code_single_use_replay_400",
    replayCodeRes.status === 400 && replayCodeRes.json?.error === "invalid_grant",
    `status=${replayCodeRes.status} error=${replayCodeRes.json?.error}`,
  );

  // 8. Live MCP Streamable HTTP call using OAuth 2.1 access token (ZERO cookies!)
  const mcpClient = new NookrelMcpClient({ baseUrl, token: at1, locale: "en" });
  const initRes = await mcpClient.initialize("2025-11-25");
  assertCheck(
    checks,
    "t136_oauth_mcp_initialize_200",
    initRes.status === 200 && Boolean(mcpClient.sessionId),
    `status=${initRes.status}`,
  );
  await mcpClient.sendInitialized();
  const listRes = await mcpClient.listTools({}, { locale: "en" });
  assertCheck(
    checks,
    "t136_oauth_mcp_tools_list_200",
    listRes.status === 200 && Array.isArray(listRes.json?.result?.tools),
    `status=${listRes.status} tools=${(listRes.json?.result?.tools || []).length}`,
  );
  const probeRes = await mcpClient.callTool(
    "nookrel.diag.progress_probe",
    { steps: 2, step_delay_ms: 10, label: "t136-oauth" },
    { progressToken: "t136-prog" },
    { locale: "en" },
  );
  assertCheck(
    checks,
    "t136_oauth_mcp_tool_call_200",
    probeRes.status === 200 && probeRes.json?.result?.isError !== true,
    `status=${probeRes.status}`,
  );
  await mcpClient.disconnect();

  // Optional official @modelcontextprotocol/sdk OAuth verification
  let sdkSummary = null;
  if (cfg.useSdk) {
    sdkSummary = await verifyWithOfficialSdkOAuth({ baseUrl, accessToken: at1 });
    assertCheck(
      checks,
      "t136_official_sdk_oauth_roundtrip",
      sdkSummary.sdk_oauth_verified && sdkSummary.has_progress_probe && !sdkSummary.call_is_error,
      JSON.stringify(sdkSummary),
    );
  }

  // 9. Wrong resource audience token rejected (either upfront 400 invalid_target or 403 INVALID_AUDIENCE / 401 on /mcp)
  const pkceAud = generatePkcePair();
  const wrongAud = "https://other-service.invalid/mcp";
  const { decRes: appAud } = await approveConsent({
    pkce: pkceAud,
    state: `st_aud_${crypto.randomUUID().slice(0, 8)}`,
    resource: wrongAud,
  });
  const codeAud = appAud.json?.code || "";
  if (codeAud) {
    const tokAud = await fetchJsonWithMeta(tokenEndpoint, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        grant_type: "authorization_code",
        client_id: clientId,
        code: codeAud,
        redirect_uri: redirectUri,
        code_verifier: pkceAud.codeVerifier,
        resource: wrongAud,
      }),
    });
    if (tokAud.status === 200 && tokAud.json?.access_token) {
      const badAudMcp = await mcpClient.postRpc(
        { jsonrpc: "2.0", id: 8801, method: "tools/list", params: {} },
        { token: tokAud.json.access_token, sessionId: null, preserveSession: true },
      );
      assertCheck(
        checks,
        "t136_wrong_audience_rejected_on_mcp",
        badAudMcp.status === 403 || badAudMcp.status === 401,
        `status=${badAudMcp.status} code=${badAudMcp.json?.code}`,
      );
    } else {
      assertCheck(
        checks,
        "t136_wrong_audience_rejected_at_token",
        tokAud.status === 400 || tokAud.status === 403,
        `status=${tokAud.status} error=${tokAud.json?.error}`,
      );
    }
  } else {
    assertCheck(
      checks,
      "t136_wrong_audience_rejected_at_authorize",
      appAud.status === 400 || appAud.status === 403,
      `status=${appAud.status}`,
    );
  }

  // 10. Refresh token rotation + reuse detection revoking ENTIRE family!
  const rotRes = await fetchJsonWithMeta(tokenEndpoint, {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      grant_type: "refresh_token",
      client_id: clientId,
      refresh_token: rt1,
      resource: expectedResource,
    }).toString(),
  });
  const at2 = rotRes.json?.access_token || "";
  const rt2 = rotRes.json?.refresh_token || "";
  assertCheck(
    checks,
    "t136_refresh_token_rotation_200",
    rotRes.status === 200 &&
      at2.startsWith("nko_at_") &&
      rt2.startsWith("nko_rt_") &&
      at2 !== at1 &&
      rt2 !== rt1,
    `status=${rotRes.status}`,
  );

  // Confirm rotated at2 works on /mcp before reuse attack
  const at2Check = await mcpClient.postRpc(
    { jsonrpc: "2.0", id: 8802, method: "tools/list", params: {} },
    { token: at2, sessionId: null, preserveSession: true },
  );
  assertCheck(checks, "t136_rotated_access_token_works_200", at2Check.status === 200, `status=${at2Check.status}`);

  // Replay old rotated rt1 -> MUST fail 400 invalid_grant AND revoke entire family (at2 + rt2)!
  const reuseRes = await fetchJsonWithMeta(tokenEndpoint, {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      grant_type: "refresh_token",
      client_id: clientId,
      refresh_token: rt1,
      resource: expectedResource,
    }).toString(),
  });
  assertCheck(
    checks,
    "t136_refresh_reuse_detected_400",
    reuseRes.status === 400 && reuseRes.json?.error === "invalid_grant",
    `status=${reuseRes.status} error=${reuseRes.json?.error}`,
  );

  const at2AfterReuse = await mcpClient.postRpc(
    { jsonrpc: "2.0", id: 8803, method: "tools/list", params: {} },
    { token: at2, sessionId: null, preserveSession: true },
  );
  assertCheck(
    checks,
    "t136_refresh_reuse_revokes_family_access_token_401",
    at2AfterReuse.status === 401,
    `status=${at2AfterReuse.status}`,
  );

  const rt2AfterReuse = await fetchJsonWithMeta(tokenEndpoint, {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      grant_type: "refresh_token",
      client_id: clientId,
      refresh_token: rt2,
      resource: expectedResource,
    }).toString(),
  });
  assertCheck(
    checks,
    "t136_refresh_reuse_revokes_family_refresh_token_400",
    rt2AfterReuse.status === 400,
    `status=${rt2AfterReuse.status}`,
  );

  // 11. RFC 7009 POST /oauth/revoke immediately invalidates access token
  const pkceRev = generatePkcePair();
  const { decRes: appRev } = await approveConsent({
    pkce: pkceRev,
    state: `st_rev_${crypto.randomUUID().slice(0, 8)}`,
  });
  const tokRev = await fetchJsonWithMeta(tokenEndpoint, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      grant_type: "authorization_code",
      client_id: clientId,
      code: appRev.json?.code,
      redirect_uri: redirectUri,
      code_verifier: pkceRev.codeVerifier,
      resource: expectedResource,
    }),
  });
  const at3 = tokRev.json?.access_token || "";
  const rfcRevokeRes = await fetchJsonWithMeta(revocationEndpoint, {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ token: at3 }).toString(),
  });
  assertCheck(
    checks,
    "t136_rfc7009_revoke_200",
    rfcRevokeRes.status === 200 && rfcRevokeRes.json?.revoked === true,
    `status=${rfcRevokeRes.status} body=${rfcRevokeRes.text}`,
  );
  const at3AfterRevoke = await mcpClient.postRpc(
    { jsonrpc: "2.0", id: 8804, method: "tools/list", params: {} },
    { token: at3, sessionId: null, preserveSession: true },
  );
  assertCheck(
    checks,
    "t136_revoked_access_token_401",
    at3AfterRevoke.status === 401,
    `status=${at3AfterRevoke.status}`,
  );

  // 12. Human delegation list & revoke endpoint (/api/v1/oauth/delegations)
  const pkceDel = generatePkcePair();
  const { decRes: appDel } = await approveConsent({
    pkce: pkceDel,
    state: `st_del_${crypto.randomUUID().slice(0, 8)}`,
  });
  const tokDel = await fetchJsonWithMeta(tokenEndpoint, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      grant_type: "authorization_code",
      client_id: clientId,
      code: appDel.json?.code,
      redirect_uri: redirectUri,
      code_verifier: pkceDel.codeVerifier,
      resource: expectedResource,
    }),
  });
  const at4 = tokDel.json?.access_token || "";
  const delUid = tokDel.json?.delegation_uid || "";
  const listDelRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/oauth/delegations`, {
    headers: { Cookie: humanCookie },
  });
  assertCheck(
    checks,
    "t136_list_human_delegations_200",
    listDelRes.status === 200 &&
      Array.isArray(listDelRes.json?.delegations) &&
      listDelRes.json.delegations.some((d) => d.delegation_uid === delUid),
    `status=${listDelRes.status} delUid=${delUid}`,
  );
  const revokeDelRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/oauth/delegations/${encodeURIComponent(delUid)}/revoke`,
    {
      method: "POST",
      headers: humanWriteHeaders,
      body: JSON.stringify({ reason: "t136-verification-revoke" }),
    },
  );
  assertCheck(
    checks,
    "t136_revoke_delegation_200",
    revokeDelRes.status === 200,
    `status=${revokeDelRes.status}`,
  );
  const at4AfterDelRevoke = await mcpClient.postRpc(
    { jsonrpc: "2.0", id: 8805, method: "tools/list", params: {} },
    { token: at4, sessionId: null, preserveSession: true },
  );
  assertCheck(
    checks,
    "t136_delegation_revoke_invalidates_token_401",
    at4AfterDelRevoke.status === 401,
    `status=${at4AfterDelRevoke.status}`,
  );

  return {
    ok: true,
    base_url: baseUrl,
    client_id: clientId,
    resource_audience: expectedResource,
    sdk: sdkSummary,
    total_checks: checks.length,
    checks,
  };
}

export const T137_CORE_TOOL_NAMES = [
  "nookrel.projects.list",
  "nookrel.projects.get",
  "nookrel.projects.progress",
  "nookrel.projects.activity",
  "nookrel.search.query",
  "nookrel.tasks.list",
  "nookrel.tasks.get",
  "nookrel.tasks.create",
  "nookrel.tasks.update",
  "nookrel.tasks.complete",
  "nookrel.tasks.comments.list",
  "nookrel.tasks.comments.create",
  "nookrel.docs.list",
  "nookrel.docs.get",
  "nookrel.docs.read_blocks",
  "nookrel.docs.create",
  "nookrel.docs.local_edit",
  "nookrel.docs.diff_preview",
  "nookrel.docs.versions",
];

export const T137_ALL_TOOL_NAMES = [
  ...T137_CORE_TOOL_NAMES,
  "nookrel.projects.request_create",
];

export function parseMcpToolResult(rpcResp) {
  const result = rpcResp?.json?.result ?? rpcResp ?? {};
  const isError = Boolean(result?.isError || rpcResp?.json?.error);
  if (result?.structuredContent && typeof result.structuredContent === "object") {
    return { isError, payload: result.structuredContent };
  }
  const text = result?.content?.[0]?.text ?? "";
  let parsed = null;
  if (typeof text === "string" && text.trim()) {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = { raw_text: text };
    }
  }
  return { isError, payload: parsed ?? rpcResp?.json?.error ?? null };
}

/**
 * Optional official `@modelcontextprotocol/sdk` T137 collaboration tools roundtrip.
 */
export async function verifyWithOfficialSdkT137(cfg) {
  const { Client } = await import("@modelcontextprotocol/sdk/client/index.js");
  const { StreamableHTTPClientTransport } = await import(
    "@modelcontextprotocol/sdk/client/streamableHttp.js"
  );
  const endpoint = new URL(
    cfg.baseUrl.endsWith("/mcp") ? cfg.baseUrl : `${cfg.baseUrl.replace(/\/+$/, "")}/mcp`,
  );
  const client = new Client({ name: "nk-official-sdk-t137-verifier", version: "1.0.0" });
  const transport = new StreamableHTTPClientTransport(endpoint, {
    requestInit: {
      headers: {
        Authorization: `Bearer ${cfg.mcpToken}`,
        "X-Nookrel-Locale": "en",
      },
    },
  });
  await client.connect(transport);
  const listed = await client.listTools();
  const names = (listed?.tools || []).map((t) => t.name);
  const missingCore = T137_CORE_TOOL_NAMES.filter((n) => !names.includes(n));

  const prjCall = await client.callTool({ name: "nookrel.projects.list", arguments: { limit: 20 } });
  const prjParsed = parseMcpToolResult(prjCall);
  const tskCall = await client.callTool({
    name: "nookrel.tasks.list",
    arguments: { project_uid: cfg.projectUid, limit: 50 },
  });
  const tskParsed = parseMcpToolResult(tskCall);
  const docCall = await client.callTool({
    name: "nookrel.docs.list",
    arguments: { project_uid: cfg.projectUid, limit: 50 },
  });
  const docParsed = parseMcpToolResult(docCall);
  await client.close();

  return {
    sdk_t137_verified:
      missingCore.length === 0 && !prjParsed.isError && !tskParsed.isError && !docParsed.isError,
    tools_count: names.length,
    missing_core: missingCore,
    projects_count: (prjParsed.payload?.data?.items || []).length,
    tasks_count: (tskParsed.payload?.data?.items || []).length,
    docs_count: (docParsed.payload?.data?.items || []).length,
  };
}

/**
 * Runs the full T137 dual-channel REST (`/api/v1/ext/...`) vs MCP (`/mcp`) parity suite
 * across all 20 collaboration tools (Projects, Search, Progress, Activity, Tasks, Comments, Docs).
 */
export async function verifyT137(cfg) {
  if (!cfg.mcpToken) {
    throw new Error("Missing MCP Bearer token (--token or NK_MCP_TOKEN)");
  }
  if (!cfg.restToken) {
    throw new Error("Missing REST Bearer token (--rest-token or NK_REST_TOKEN) for dual-channel parity");
  }
  const baseUrl = String(cfg.baseUrl || "http://127.0.0.1:18080").replace(/\/+$/, "");
  const rest = new NookrelRestClient({ baseUrl, token: cfg.restToken, locale: "en" });
  const mcp = new NookrelMcpClient({ baseUrl, token: cfg.mcpToken, locale: "en" });
  const checks = [];
  const tag = crypto.randomUUID().slice(0, 8);
  const authExtras = cfg.preauthUid
    ? { preauth_uid: cfg.preauthUid }
    : cfg.approvalUid
      ? { approval_uid: cfg.approvalUid }
      : {};

  // 1. Initialize MCP session & verify bilingual zh-CN / en tool discovery for T137 tools
  const initRes = await mcp.initialize("2025-11-25");
  assertCheck(checks, "t137_mcp_initialize_200", initRes.status === 200 && Boolean(mcp.sessionId), `status=${initRes.status}`);
  await mcp.sendInitialized();

  const toolsZh = await mcp.listTools({}, { locale: "zh-CN" });
  const toolsEn = await mcp.listTools({}, { locale: "en" });
  const listZh = toolsZh.json?.result?.tools || [];
  const listEn = toolsEn.json?.result?.tools || [];
  const namesZh = listZh.map((t) => t.name);
  const namesEn = listEn.map((t) => t.name);
  const missingCore = T137_CORE_TOOL_NAMES.filter((n) => !namesEn.includes(n));
  assertCheck(
    checks,
    "t137_bilingual_discovery_all_core_tools_present",
    toolsZh.status === 200 &&
      toolsEn.status === 200 &&
      JSON.stringify(namesZh) === JSON.stringify(namesEn) &&
      missingCore.length === 0,
    `total=${namesEn.length} missing=${missingCore.join(",")}`,
  );
  const sampleZh = listZh.find((t) => t.name === "nookrel.tasks.create");
  const sampleEn = listEn.find((t) => t.name === "nookrel.tasks.create");
  assertCheck(
    checks,
    "t137_bilingual_descriptions_localized_schema_invariant",
    Boolean(sampleZh?.description && sampleEn?.description) &&
      sampleZh.description !== sampleEn.description &&
      /[\u4e00-\u9fff]/.test(sampleZh.description) &&
      JSON.stringify(sampleZh.inputSchema) === JSON.stringify(sampleEn.inputSchema),
    `zh="${sampleZh?.description}" en="${sampleEn?.description}"`,
  );

  // 2. Projects list & get parity
  const restProjects = await rest.listProjects({ limit: 50 });
  const mcpProjectsRaw = await mcp.callTool("nookrel.projects.list", { limit: 50 });
  const mcpProjects = parseMcpToolResult(mcpProjectsRaw);
  const restProjUids = (restProjects.json?.items || []).map((p) => p.project_uid).sort();
  const mcpProjUids = (mcpProjects.payload?.data?.items || []).map((p) => p.project_uid).sort();
  assertCheck(
    checks,
    "t137_projects_list_parity",
    restProjects.status === 200 &&
      !mcpProjects.isError &&
      mcpProjects.payload?.channel === "mcp" &&
      JSON.stringify(restProjUids) === JSON.stringify(mcpProjUids) &&
      restProjUids.length >= 1,
    `rest=${restProjUids.join(",")} mcp=${mcpProjUids.join(",")}`,
  );

  const projectUid = cfg.projectUid || restProjUids[0];
  const restProjGet = await rest.getProject(projectUid);
  const mcpProjGet = parseMcpToolResult(await mcp.callTool("nookrel.projects.get", { project_uid: projectUid }));
  const restProjObj = restProjGet.json?.project ?? restProjGet.json;
  const mcpProjObj = mcpProjGet.payload?.data;
  assertCheck(
    checks,
    "t137_projects_get_parity",
    restProjGet.status === 200 &&
      !mcpProjGet.isError &&
      restProjObj?.project_uid === projectUid &&
      mcpProjObj?.project_uid === projectUid &&
      restProjObj?.name === mcpProjObj?.name,
    `rest_name=${restProjObj?.name} mcp_name=${mcpProjObj?.name}`,
  );

  // 3. Progress & Activity parity
  const restProg = await rest.getProjectProgress(projectUid, { due_soon_days: 7 });
  const mcpProg = parseMcpToolResult(
    await mcp.callTool("nookrel.projects.progress", { project_uid: projectUid, due_soon_days: 7 }),
  );
  assertCheck(
    checks,
    "t137_projects_progress_parity",
    restProg.status === 200 &&
      !mcpProg.isError &&
      Boolean(restProg.json?.progress ?? restProg.json) &&
      Boolean(mcpProg.payload?.data),
    `rest_status=${restProg.status} mcp_err=${mcpProg.isError}`,
  );

  const restAct0 = await rest.listProjectActivity(projectUid, { limit: 20 });
  const mcpAct0 = parseMcpToolResult(
    await mcp.callTool("nookrel.projects.activity", { project_uid: projectUid, limit: 20 }),
  );
  assertCheck(
    checks,
    "t137_projects_activity_parity",
    restAct0.status === 200 &&
      !mcpAct0.isError &&
      Array.isArray(restAct0.json?.items) &&
      Array.isArray(mcpAct0.payload?.data?.items),
    `rest_count=${restAct0.json?.items?.length} mcp_count=${mcpAct0.payload?.data?.items?.length}`,
  );

  // 4. Optional project creation request parity (nookrel.projects.request_create)
  if (cfg.ownerUserUid) {
    const restReqCreate = await rest.createProjectRequest(
      {
        name: `T137 RestReq ${tag}`,
        owner_user_uid: cfg.ownerUserUid,
        description: "T137 parity request via REST",
      },
      `t137-rest-req-${tag}`,
    );
    const mcpReqCreate = parseMcpToolResult(
      await mcp.callTool("nookrel.projects.request_create", {
        name: `T137 McpReq ${tag}`,
        owner_user_uid: cfg.ownerUserUid,
        description: "T137 parity request via MCP",
        idempotency_key: `t137-mcp-req-${tag}`,
      }),
    );
    const bothAllowed =
      (restReqCreate.status === 201 || restReqCreate.status === 200) && !mcpReqCreate.isError;
    const bothForbidden =
      restReqCreate.status === 403 &&
      restReqCreate.json?.code === "PROJECT_CREATE_FORBIDDEN" &&
      mcpReqCreate.isError &&
      (mcpReqCreate.payload?.code === "PROJECT_CREATE_FORBIDDEN" ||
        mcpReqCreate.payload?.code === "FORBIDDEN");
    assertCheck(
      checks,
      "t137_projects_request_create_parity",
      bothAllowed || bothForbidden,
      `rest=${restReqCreate.status}/${restReqCreate.json?.code} mcp_err=${mcpReqCreate.isError}/${mcpReqCreate.payload?.code}`,
    );
  }

  // 5. Tasks create / list / get / update / stale-409 / comments / complete parity
  const restTaskCreate = await rest.createTask(projectUid, {
    title: `T137 REST Task ${tag}`,
    description: `Dual channel REST task ${tag}`,
    priority: "medium",
    status: "todo",
    ...authExtras,
  });
  const mcpTaskCreate = parseMcpToolResult(
    await mcp.callTool("nookrel.tasks.create", {
      project_uid: projectUid,
      title: `T137 MCP Task ${tag}`,
      description: `Dual channel MCP task ${tag}`,
      priority: "medium",
      status: "todo",
      ...authExtras,
    }),
  );
  const restTaskUid = restTaskCreate.json?.task?.task_uid || "";
  const mcpTaskUid = mcpTaskCreate.payload?.data?.task_uid || "";
  const restTaskV1 = restTaskCreate.json?.task?.version ?? 1;
  const mcpTaskV1 = mcpTaskCreate.payload?.data?.version ?? 1;
  assertCheck(
    checks,
    "t137_tasks_create_parity",
    restTaskCreate.status === 201 &&
      Boolean(restTaskUid) &&
      !mcpTaskCreate.isError &&
      Boolean(mcpTaskUid),
    `rest_uid=${restTaskUid} mcp_uid=${mcpTaskUid}`,
  );

  // Cross-channel list & get parity
  const restTaskList = await rest.listTasks(projectUid, { limit: 100 });
  const mcpTaskList = parseMcpToolResult(
    await mcp.callTool("nookrel.tasks.list", { project_uid: projectUid, limit: 100 }),
  );
  const restTaskUids = (restTaskList.json?.items || []).map((t) => t.task_uid).sort();
  const mcpTaskUids = (mcpTaskList.payload?.data?.items || []).map((t) => t.task_uid).sort();
  assertCheck(
    checks,
    "t137_tasks_list_cross_channel_parity",
    restTaskList.status === 200 &&
      !mcpTaskList.isError &&
      JSON.stringify(restTaskUids) === JSON.stringify(mcpTaskUids) &&
      restTaskUids.includes(restTaskUid) &&
      restTaskUids.includes(mcpTaskUid),
    `count=${restTaskUids.length}`,
  );

  const restGetMcpTask = await rest.getTask(projectUid, mcpTaskUid);
  const mcpGetMcpTask = parseMcpToolResult(
    await mcp.callTool("nookrel.tasks.get", { project_uid: projectUid, task_uid: mcpTaskUid }),
  );
  assertCheck(
    checks,
    "t137_tasks_get_parity",
    restGetMcpTask.status === 200 &&
      !mcpGetMcpTask.isError &&
      restGetMcpTask.json?.task?.title === mcpGetMcpTask.payload?.data?.title &&
      restGetMcpTask.json?.task?.version === mcpGetMcpTask.payload?.data?.version,
    `title=${mcpGetMcpTask.payload?.data?.title}`,
  );

  // Search parity for newly created tasks
  const restSearch = await rest.search({ q: tag, project_uid: projectUid, limit: 20 });
  const mcpSearch = parseMcpToolResult(
    await mcp.callTool("nookrel.search.query", { q: tag, project_uid: projectUid, limit: 20 }),
  );
  const restSearchIds = (restSearch.json?.items || []).map((i) => i.entity_uid || i.uid || i.id).sort();
  const mcpSearchIds = (mcpSearch.payload?.data?.items || []).map((i) => i.entity_uid || i.uid || i.id).sort();
  assertCheck(
    checks,
    "t137_search_query_parity",
    restSearch.status === 200 &&
      !mcpSearch.isError &&
      JSON.stringify(restSearchIds) === JSON.stringify(mcpSearchIds),
    `hits=${restSearchIds.length}`,
  );

  // Task update + stale VERSION_CONFLICT parity
  const restTaskUpd = await rest.updateTask(projectUid, restTaskUid, {
    expected_version: restTaskV1,
    title: `T137 REST Task Updated ${tag}`,
    ...authExtras,
  });
  const mcpTaskUpd = parseMcpToolResult(
    await mcp.callTool("nookrel.tasks.update", {
      project_uid: projectUid,
      task_uid: mcpTaskUid,
      expected_version: mcpTaskV1,
      title: `T137 MCP Task Updated ${tag}`,
      ...authExtras,
    }),
  );
  const restTaskV2 = restTaskUpd.json?.task?.version ?? 2;
  const mcpTaskV2 = mcpTaskUpd.payload?.data?.version ?? 2;
  assertCheck(
    checks,
    "t137_tasks_update_parity",
    restTaskUpd.status === 200 &&
      !mcpTaskUpd.isError &&
      restTaskV2 > restTaskV1 &&
      mcpTaskV2 > mcpTaskV1,
    `rest_v=${restTaskV2} mcp_v=${mcpTaskV2}`,
  );

  const restTaskStale = await rest.updateTask(projectUid, restTaskUid, {
    expected_version: restTaskV1,
    title: "STALE_REST",
    ...authExtras,
  });
  const mcpTaskStale = parseMcpToolResult(
    await mcp.callTool("nookrel.tasks.update", {
      project_uid: projectUid,
      task_uid: mcpTaskUid,
      expected_version: mcpTaskV1,
      title: "STALE_MCP",
      ...authExtras,
    }),
  );
  assertCheck(
    checks,
    "t137_tasks_stale_version_conflict_parity",
    restTaskStale.status === 409 &&
      restTaskStale.json?.code === "VERSION_CONFLICT" &&
      mcpTaskStale.isError &&
      mcpTaskStale.payload?.code === "VERSION_CONFLICT" &&
      mcpTaskStale.payload?.current_version === mcpTaskV2,
    `rest=${restTaskStale.status}/${restTaskStale.json?.code} mcp=${mcpTaskStale.payload?.code}/cur=${mcpTaskStale.payload?.current_version}`,
  );

  // Task comments create + list parity
  const restCmtCreate = await rest.createTaskComment(projectUid, mcpTaskUid, {
    body: `T137 REST comment ${tag}`,
    ...authExtras,
  });
  const mcpCmtCreate = parseMcpToolResult(
    await mcp.callTool("nookrel.tasks.comments.create", {
      project_uid: projectUid,
      task_uid: mcpTaskUid,
      body: `T137 MCP comment ${tag}`,
      ...authExtras,
    }),
  );
  assertCheck(
    checks,
    "t137_task_comments_create_parity",
    restCmtCreate.status === 201 && !mcpCmtCreate.isError,
    `rest=${restCmtCreate.status} mcp_err=${mcpCmtCreate.isError}`,
  );

  const restCmtList = await rest.listTaskComments(projectUid, mcpTaskUid, { limit: 20 });
  const mcpCmtList = parseMcpToolResult(
    await mcp.callTool("nookrel.tasks.comments.list", {
      project_uid: projectUid,
      task_uid: mcpTaskUid,
      limit: 20,
    }),
  );
  const restCmtIds = (restCmtList.json?.items || []).map((c) => c.comment_uid).sort();
  const mcpCmtIds = (mcpCmtList.payload?.data?.items || []).map((c) => c.comment_uid).sort();
  assertCheck(
    checks,
    "t137_task_comments_list_parity",
    restCmtList.status === 200 &&
      !mcpCmtList.isError &&
      JSON.stringify(restCmtIds) === JSON.stringify(mcpCmtIds) &&
      restCmtIds.length >= 2,
    `count=${restCmtIds.length}`,
  );

  // Normal task complete parity
  const restComplete = await rest.completeTask(projectUid, restTaskUid, {
    expected_version: restTaskV2,
    ...authExtras,
  });
  const mcpComplete = parseMcpToolResult(
    await mcp.callTool("nookrel.tasks.complete", {
      project_uid: projectUid,
      task_uid: mcpTaskUid,
      expected_version: mcpTaskV2,
      ...authExtras,
    }),
  );
  assertCheck(
    checks,
    "t137_normal_task_complete_parity",
    restComplete.status === 200 &&
      restComplete.json?.task?.status === "done" &&
      !mcpComplete.isError &&
      mcpComplete.payload?.data?.status === "done",
    `rest=${restComplete.json?.task?.status} mcp=${mcpComplete.payload?.data?.status}`,
  );

  // Agent-assigned task complete MUST fail 409 AGENT_TASK_REQUIRES_DELIVERY_FLOW on BOTH channels
  let agentTaskUid = cfg.agentTaskUid || "";
  let agentTaskVer = 1;
  if (!agentTaskUid) {
    const found = (restTaskList.json?.items || []).find((t) => t?.assignee_kind === "agent");
    if (found) {
      agentTaskUid = found.task_uid;
      agentTaskVer = found.version ?? 1;
    }
  } else {
    const got = await rest.getTask(projectUid, agentTaskUid);
    if (got.status === 200) agentTaskVer = got.json?.task?.version ?? 1;
  }
  if (agentTaskUid) {
    const restAgentBlock = await rest.completeTask(projectUid, agentTaskUid, {
      expected_version: agentTaskVer,
      ...authExtras,
    });
    const mcpAgentBlock = parseMcpToolResult(
      await mcp.callTool("nookrel.tasks.complete", {
        project_uid: projectUid,
        task_uid: agentTaskUid,
        expected_version: agentTaskVer,
        ...authExtras,
      }),
    );
    assertCheck(
      checks,
      "t137_agent_task_complete_delivery_flow_parity",
      restAgentBlock.status === 409 &&
        restAgentBlock.json?.code === "AGENT_TASK_REQUIRES_DELIVERY_FLOW" &&
        mcpAgentBlock.isError &&
        mcpAgentBlock.payload?.code === "AGENT_TASK_REQUIRES_DELIVERY_FLOW",
      `rest=${restAgentBlock.status}/${restAgentBlock.json?.code} mcp=${mcpAgentBlock.payload?.code}`,
    );
  }

  // 6. Block-scoped Docs create / list / get / read_blocks / diff_preview / local_edit / stale-409 / versions parity
  const docBlocksInput = [
    { block_type: "paragraph", content: [{ type: "text", text: `Anchor invariant ${tag}` }] },
    { block_type: "paragraph", content: [{ type: "text", text: `Editable target ${tag}` }] },
  ];
  const restDocCreate = await rest.createDoc(projectUid, {
    title: `T137 REST Doc ${tag}`,
    blocks: docBlocksInput,
    ...authExtras,
  });
  const mcpDocCreate = parseMcpToolResult(
    await mcp.callTool("nookrel.docs.create", {
      project_uid: projectUid,
      title: `T137 MCP Doc ${tag}`,
      blocks: docBlocksInput,
      ...authExtras,
    }),
  );
  const restDocUid = restDocCreate.json?.doc?.doc_uid || "";
  const mcpDocUid = mcpDocCreate.payload?.data?.doc_uid || "";
  const restDocV1 = restDocCreate.json?.doc?.current_version ?? restDocCreate.json?.doc?.version ?? 1;
  const mcpDocV1 = mcpDocCreate.payload?.data?.current_version ?? mcpDocCreate.payload?.data?.version ?? 1;
  assertCheck(
    checks,
    "t137_docs_create_parity",
    restDocCreate.status === 201 && Boolean(restDocUid) && !mcpDocCreate.isError && Boolean(mcpDocUid),
    `rest_doc=${restDocUid} mcp_doc=${mcpDocUid}`,
  );

  const restDocList = await rest.listDocs(projectUid, { limit: 100 });
  const mcpDocList = parseMcpToolResult(
    await mcp.callTool("nookrel.docs.list", { project_uid: projectUid, limit: 100 }),
  );
  const restDocUids = (restDocList.json?.items || []).map((d) => d.doc_uid).sort();
  const mcpDocUids = (mcpDocList.payload?.data?.items || []).map((d) => d.doc_uid).sort();
  assertCheck(
    checks,
    "t137_docs_list_cross_channel_parity",
    restDocList.status === 200 &&
      !mcpDocList.isError &&
      JSON.stringify(restDocUids) === JSON.stringify(mcpDocUids) &&
      restDocUids.includes(restDocUid) &&
      restDocUids.includes(mcpDocUid),
    `count=${restDocUids.length}`,
  );

  const restDocGet = await rest.getDoc(projectUid, mcpDocUid);
  const mcpDocGet = parseMcpToolResult(
    await mcp.callTool("nookrel.docs.get", { project_uid: projectUid, doc_uid: mcpDocUid }),
  );
  assertCheck(
    checks,
    "t137_docs_get_parity",
    restDocGet.status === 200 &&
      !mcpDocGet.isError &&
      restDocGet.json?.doc?.title === mcpDocGet.payload?.data?.title,
    `title=${mcpDocGet.payload?.data?.title}`,
  );

  const restBlocks = await rest.readDocBlocks(projectUid, mcpDocUid);
  const mcpBlocks = parseMcpToolResult(
    await mcp.callTool("nookrel.docs.read_blocks", { project_uid: projectUid, doc_uid: mcpDocUid }),
  );
  const rBlockList = restBlocks.json?.blocks || [];
  const mBlockList = mcpBlocks.payload?.data?.blocks || [];
  assertCheck(
    checks,
    "t137_docs_read_blocks_parity",
    restBlocks.status === 200 &&
      !mcpBlocks.isError &&
      rBlockList.length >= 2 &&
      JSON.stringify(rBlockList.map((b) => b.block_uid)) === JSON.stringify(mBlockList.map((b) => b.block_uid)),
    `blocks=${rBlockList.length}`,
  );

  const anchorBlock = mBlockList[0];
  const targetBlock = mBlockList[1];
  const mcpEditOps = [
    {
      op: "update",
      block_uid: targetBlock.block_uid,
      block_type: "paragraph",
      content: [{ type: "text", text: `Edited via MCP ${tag}` }],
    },
  ];

  // Zero-write diff_preview parity
  const restDiff = await rest.previewDocDiff(projectUid, mcpDocUid, {
    expected_version: mcpDocV1,
    ops: mcpEditOps,
  });
  const mcpDiff = parseMcpToolResult(
    await mcp.callTool("nookrel.docs.diff_preview", {
      project_uid: projectUid,
      doc_uid: mcpDocUid,
      expected_version: mcpDocV1,
      ops: mcpEditOps,
    }),
  );
  const docAfterPreview = await rest.getDoc(projectUid, mcpDocUid);
  assertCheck(
    checks,
    "t137_docs_diff_preview_zero_write_parity",
    restDiff.status === 200 &&
      !mcpDiff.isError &&
      (docAfterPreview.json?.doc?.current_version ?? docAfterPreview.json?.doc?.version) === mcpDocV1,
    `ver=${docAfterPreview.json?.doc?.current_version ?? docAfterPreview.json?.doc?.version}`,
  );

  // Local edit preserves untouched anchorBlock verbatim + increments version
  const mcpLocalEdit = parseMcpToolResult(
    await mcp.callTool("nookrel.docs.local_edit", {
      project_uid: projectUid,
      doc_uid: mcpDocUid,
      expected_version: mcpDocV1,
      ops: mcpEditOps,
      ...authExtras,
    }),
  );
  const mcpDocV2 = mcpLocalEdit.payload?.data?.current_version ?? mcpLocalEdit.payload?.data?.version ?? 2;
  const blocksAfterEdit = await rest.readDocBlocks(projectUid, mcpDocUid);
  const anchorAfter = (blocksAfterEdit.json?.blocks || []).find((b) => b.block_uid === anchorBlock.block_uid);
  const targetAfter = (blocksAfterEdit.json?.blocks || []).find((b) => b.block_uid === targetBlock.block_uid);
  assertCheck(
    checks,
    "t137_docs_local_edit_preserves_untouched_block",
    !mcpLocalEdit.isError &&
      mcpDocV2 > mcpDocV1 &&
      Boolean(anchorAfter && targetAfter) &&
      JSON.stringify(anchorAfter.content) === JSON.stringify(anchorBlock.content) &&
      JSON.stringify(targetAfter.content).includes(`Edited via MCP ${tag}`),
    `v2=${mcpDocV2}`,
  );

  // Stale doc version conflict parity
  const restDocStale = await rest.localEditDoc(projectUid, mcpDocUid, {
    expected_version: mcpDocV1,
    ops: mcpEditOps,
    ...authExtras,
  });
  const mcpDocStale = parseMcpToolResult(
    await mcp.callTool("nookrel.docs.local_edit", {
      project_uid: projectUid,
      doc_uid: mcpDocUid,
      expected_version: mcpDocV1,
      ops: mcpEditOps,
      ...authExtras,
    }),
  );
  assertCheck(
    checks,
    "t137_docs_stale_version_conflict_parity",
    restDocStale.status === 409 &&
      restDocStale.json?.code === "VERSION_CONFLICT" &&
      mcpDocStale.isError &&
      mcpDocStale.payload?.code === "VERSION_CONFLICT",
    `rest=${restDocStale.status}/${restDocStale.json?.code} mcp=${mcpDocStale.payload?.code}`,
  );

  // Versions list parity
  const restVers = await rest.listDocVersions(projectUid, mcpDocUid);
  const mcpVers = parseMcpToolResult(
    await mcp.callTool("nookrel.docs.versions", { project_uid: projectUid, doc_uid: mcpDocUid }),
  );
  const rVerLen = (restVers.json?.versions || []).length;
  const mVerLen = (mcpVers.payload?.data?.versions || []).length;
  assertCheck(
    checks,
    "t137_docs_versions_parity",
    restVers.status === 200 && !mcpVers.isError && rVerLen >= 2 && rVerLen === mVerLen,
    `rest_vers=${rVerLen} mcp_vers=${mVerLen}`,
  );

  // 7. Unauthorized project isolation parity (404 / denial on both channels)
  if (cfg.unauthorizedProjectUid) {
    const restUnauth = await rest.getProject(cfg.unauthorizedProjectUid);
    const mcpUnauth = parseMcpToolResult(
      await mcp.callTool("nookrel.projects.get", { project_uid: cfg.unauthorizedProjectUid }),
    );
    assertCheck(
      checks,
      "t137_unauthorized_project_404_parity",
      restUnauth.status === 404 && mcpUnauth.isError && mcpUnauth.payload?.status === 404,
      `rest=${restUnauth.status} mcp=${mcpUnauth.payload?.status}/${mcpUnauth.payload?.code}`,
    );
  }

  // 8. Optional unapproved write zero-write parity
  if (cfg.unapprovedToken && cfg.unapprovedRestToken) {
    const unappRest = new NookrelRestClient({ baseUrl, token: cfg.unapprovedRestToken });
    const unappMcp = new NookrelMcpClient({ baseUrl, token: cfg.unapprovedToken });
    await unappMcp.initialize("2025-11-25");
    await unappMcp.sendInitialized();
    const rDeny = await unappRest.createTask(projectUid, {
      title: `Unapproved REST ${tag}`,
      priority: "low",
      status: "todo",
    });
    const mDeny = parseMcpToolResult(
      await unappMcp.callTool("nookrel.tasks.create", {
        project_uid: projectUid,
        title: `Unapproved MCP ${tag}`,
        priority: "low",
        status: "todo",
      }),
    );
    await unappMcp.disconnect();
    assertCheck(
      checks,
      "t137_unapproved_write_zero_write_parity",
      rDeny.status === 403 &&
        rDeny.json?.code === "APPROVAL_REQUIRED" &&
        mDeny.isError &&
        mDeny.payload?.code === "APPROVAL_REQUIRED",
      `rest=${rDeny.status}/${rDeny.json?.code} mcp=${mDeny.payload?.code}`,
    );
  }

  await mcp.disconnect();

  // 9. Optional official @modelcontextprotocol/sdk T137 roundtrip
  let sdkSummary = null;
  if (cfg.useSdk) {
    sdkSummary = await verifyWithOfficialSdkT137({
      baseUrl,
      mcpToken: cfg.mcpToken,
      projectUid,
    });
    assertCheck(
      checks,
      "t137_official_sdk_roundtrip",
      sdkSummary.sdk_t137_verified,
      JSON.stringify(sdkSummary),
    );
  }

  return {
    ok: true,
    base_url: baseUrl,
    project_uid: projectUid,
    mcp_token_redacted: redactSecret(cfg.mcpToken),
    rest_token_redacted: redactSecret(cfg.restToken),
    sdk: sdkSummary,
    total_checks: checks.length,
    checks,
  };
}

export const T138_ALL_TOOL_NAMES = [
  // Tables (15)
  "nookrel.tables.list",
  "nookrel.tables.create",
  "nookrel.tables.schema.get",
  "nookrel.tables.fields.create",
  "nookrel.tables.fields.update",
  "nookrel.tables.relations.create",
  "nookrel.tables.formulas.validate",
  "nookrel.tables.formulas.set",
  "nookrel.tables.views.list",
  "nookrel.tables.views.create",
  "nookrel.tables.records.query",
  "nookrel.tables.records.aggregate",
  "nookrel.tables.records.batch",
  "nookrel.tables.autofill.run",
  "nookrel.tables.export",
  // Workbooks (14)
  "nookrel.workbooks.list",
  "nookrel.workbooks.create",
  "nookrel.workbooks.sheets.list",
  "nookrel.workbooks.sheets.create",
  "nookrel.workbooks.ranges.read",
  "nookrel.workbooks.ranges.write",
  "nookrel.workbooks.ranges.append",
  "nookrel.workbooks.ranges.format",
  "nookrel.workbooks.ranges.formula",
  "nookrel.workbooks.recalc",
  "nookrel.workbooks.verify",
  "nookrel.workbooks.versions.list",
  "nookrel.workbooks.versions.save",
  "nookrel.workbooks.export",
  // Files (7)
  "nookrel.files.list",
  "nookrel.files.versions",
  "nookrel.files.upload.create",
  "nookrel.files.upload.chunk",
  "nookrel.files.upload.complete",
  "nookrel.files.download",
  "nookrel.files.parse_status",
  // Execution & Recovery (9)
  "nookrel.plans.create",
  "nookrel.plans.submit",
  "nookrel.approvals.get",
  "nookrel.runs.get",
  "nookrel.runs.cancel",
  "nookrel.runs.retry",
  "nookrel.runs.request_restore",
  "nookrel.resources.versions",
  "nookrel.result_refs.get",
];

/**
 * Optional official `@modelcontextprotocol/sdk` T138 data & execution tools roundtrip.
 */
export async function verifyWithOfficialSdkT138(cfg) {
  const { Client } = await import("@modelcontextprotocol/sdk/client/index.js");
  const { StreamableHTTPClientTransport } = await import(
    "@modelcontextprotocol/sdk/client/streamableHttp.js"
  );
  const endpoint = new URL(
    cfg.baseUrl.endsWith("/mcp") ? cfg.baseUrl : `${cfg.baseUrl.replace(/\/+$/, "")}/mcp`,
  );
  const client = new Client({ name: "nk-official-sdk-t138-verifier", version: "1.0.0" });
  const transport = new StreamableHTTPClientTransport(endpoint, {
    requestInit: {
      headers: {
        Authorization: `Bearer ${cfg.mcpToken}`,
        "X-Nookrel-Locale": "en",
      },
    },
  });
  await client.connect(transport);
  const listed = await client.listTools();
  const names = (listed?.tools || []).map((t) => t.name);
  const missing = T138_ALL_TOOL_NAMES.filter((n) => !names.includes(n));

  const tblCall = parseMcpToolResult(
    await client.callTool({ name: "nookrel.tables.list", arguments: { project_uid: cfg.projectUid, limit: 20 } }),
  );
  const wbCall = parseMcpToolResult(
    await client.callTool({ name: "nookrel.workbooks.list", arguments: { project_uid: cfg.projectUid, limit: 20 } }),
  );
  const fileCall = parseMcpToolResult(
    await client.callTool({ name: "nookrel.files.list", arguments: { project_uid: cfg.projectUid, limit: 20 } }),
  );
  await client.close();

  return {
    sdk_t138_verified: missing.length === 0 && !tblCall.isError && !wbCall.isError && !fileCall.isError,
    tools_count: names.length,
    missing_tools: missing,
    tables_count: (tblCall.payload?.data?.items || []).length,
    workbooks_count: (wbCall.payload?.data?.items || wbCall.payload?.data?.workbooks || []).length,
    files_count: (fileCall.payload?.data?.items || []).length,
  };
}

/**
 * Runs the full T138 dual-channel REST (`/api/v1/ext/...`) vs MCP (`/mcp`) parity suite
 * across Tables (15), Workbooks (14), Files (7), and Execution & Recovery (9) — 45 tools total!
 */
export async function verifyT138(cfg) {
  if (!cfg.mcpToken) {
    throw new Error("Missing MCP Bearer token (--token or NK_MCP_TOKEN)");
  }
  if (!cfg.restToken) {
    throw new Error("Missing REST Bearer token (--rest-token or NK_REST_TOKEN) for dual-channel parity");
  }
  const baseUrl = String(cfg.baseUrl || "http://127.0.0.1:18080").replace(/\/+$/, "");
  const rest = new NookrelRestClient({ baseUrl, token: cfg.restToken, locale: "en" });
  const mcp = new NookrelMcpClient({ baseUrl, token: cfg.mcpToken, locale: "en" });
  const checks = [];
  const tag = crypto.randomUUID().slice(0, 8);
  const authExtras = cfg.preauthUid
    ? { preauth_uid: cfg.preauthUid }
    : cfg.approvalUid
      ? { approval_uid: cfg.approvalUid }
      : {};

  // 1. Initialize MCP session & verify bilingual zh-CN / en discovery of all 45 T138 tools
  const initRes = await mcp.initialize("2025-11-25");
  assertCheck(checks, "t138_mcp_initialize_200", initRes.status === 200 && Boolean(mcp.sessionId), `status=${initRes.status}`);
  await mcp.sendInitialized();

  const toolsZh = await mcp.listTools({}, { locale: "zh-CN" });
  const toolsEn = await mcp.listTools({}, { locale: "en" });
  const listZh = toolsZh.json?.result?.tools || [];
  const listEn = toolsEn.json?.result?.tools || [];
  const namesZh = listZh.map((t) => t.name);
  const namesEn = listEn.map((t) => t.name);
  const missingT138 = T138_ALL_TOOL_NAMES.filter((n) => !namesEn.includes(n));
  assertCheck(
    checks,
    "t138_bilingual_discovery_all_45_tools_present",
    toolsZh.status === 200 &&
      toolsEn.status === 200 &&
      JSON.stringify(namesZh) === JSON.stringify(namesEn) &&
      missingT138.length === 0,
    `total=${namesEn.length} missing=${missingT138.join(",")}`,
  );
  const sampleZh = listZh.find((t) => t.name === "nookrel.workbooks.export");
  const sampleEn = listEn.find((t) => t.name === "nookrel.workbooks.export");
  assertCheck(
    checks,
    "t138_bilingual_descriptions_localized_schema_invariant",
    Boolean(sampleZh?.description && sampleEn?.description) &&
      sampleZh.description !== sampleEn.description &&
      /[\u4e00-\u9fff]/.test(sampleZh.description) &&
      JSON.stringify(sampleZh.inputSchema) === JSON.stringify(sampleEn.inputSchema),
    `zh="${sampleZh?.description}" en="${sampleEn?.description}"`,
  );
  const afToolEn = listEn.find((t) => t.name === "nookrel.tables.autofill.run");
  assertCheck(
    checks,
    "t138_autofill_schema_omits_mock_outputs",
    Boolean(afToolEn) && !("mock_outputs" in (afToolEn?.inputSchema?.properties || {})),
    `props=${Object.keys(afToolEn?.inputSchema?.properties || {}).join(",")}`,
  );

  let projectUid = cfg.projectUid || "";
  if (!projectUid) {
    const pList = await rest.listProjects({ limit: 5 });
    projectUid = pList.json?.items?.[0]?.project_uid || "";
  }
  assertCheck(checks, "t138_has_project_uid", Boolean(projectUid), `project_uid=${projectUid}`);

  // =========================================================================
  // Group A: Structured Tables (15 tools) + Sensitive Redaction Parity
  // =========================================================================
  const mcpVendor = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.create", {
      project_uid: projectUid,
      name: `T138Vendors-${tag}`,
      description: "Vendor directory",
      initial_fields: [{ name: "Vendor", field_type: "text", is_primary: true }],
      ...authExtras,
    }),
  );
  const vendorTableUid = mcpVendor.payload?.data?.table_uid || "";
  assertCheck(checks, "t138_tables_create_vendor_mcp", !mcpVendor.isError && Boolean(vendorTableUid), `uid=${vendorTableUid}`);

  const mcpAsset = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.create", {
      project_uid: projectUid,
      name: `T138Assets-${tag}`,
      description: "Assets parity table",
      initial_fields: [
        { name: "Name", field_type: "text", is_primary: true },
        { name: "Qty", field_type: "integer" },
        { name: "Annual", field_type: "formula" },
      ],
      ...authExtras,
    }),
  );
  const assetTable = mcpAsset.payload?.data;
  const assetTableUid = assetTable?.table_uid || "";
  const tFields = assetTable?.fields || [];
  const nameFid = tFields.find((f) => f.name === "Name")?.field_uid || "";
  const qtyFid = tFields.find((f) => f.name === "Qty")?.field_uid || "";
  const formulaFid = tFields.find((f) => f.name === "Annual")?.field_uid || "";
  assertCheck(
    checks,
    "t138_tables_create_asset_mcp",
    !mcpAsset.isError && Boolean(assetTableUid && nameFid && qtyFid && formulaFid),
    `uid=${assetTableUid} err=${mcpAsset.payload?.code || ""}`,
  );

  // tables.list + schema.get parity with REST
  const restTblList = await rest.listTables(projectUid, { limit: 100 });
  const mcpTblList = parseMcpToolResult(await mcp.callTool("nookrel.tables.list", { project_uid: projectUid, limit: 100 }));
  const rTblUids = (restTblList.json?.items || []).map((t) => t.table_uid).sort();
  const mTblUids = (mcpTblList.payload?.data?.items || []).map((t) => t.table_uid).sort();
  assertCheck(
    checks,
    "t138_tables_list_parity",
    restTblList.status === 200 && !mcpTblList.isError && JSON.stringify(rTblUids) === JSON.stringify(mTblUids),
    `count=${rTblUids.length}`,
  );

  const restSchema = await rest.getTableSchema(projectUid, assetTableUid);
  const mcpSchema = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.schema.get", { project_uid: projectUid, table_uid: assetTableUid }),
  );
  assertCheck(
    checks,
    "t138_tables_schema_get_parity",
    restSchema.status === 200 &&
      !mcpSchema.isError &&
      restSchema.json?.table?.table_uid === mcpSchema.payload?.data?.table_uid,
    `uid=${assetTableUid}`,
  );

  // fields.create + fields.update + relations.create + formulas.validate + formulas.set (valid + circular reject) + views.create/list
  const addField = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.fields.create", {
      project_uid: projectUid,
      table_uid: assetTableUid,
      name: "Summary",
      field_type: "text",
      ...authExtras,
    }),
  );
  const summaryFid = addField.payload?.data?.field?.field_uid || addField.payload?.data?.field_uid || "";
  assertCheck(checks, "t138_tables_fields_create_mcp", !addField.isError && Boolean(summaryFid), `fid=${summaryFid}`);

  const updField = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.fields.update", {
      project_uid: projectUid,
      table_uid: assetTableUid,
      field_uid: summaryFid,
      description: `Summary field ${tag}`,
      ...authExtras,
    }),
  );
  assertCheck(checks, "t138_tables_fields_update_mcp", !updField.isError, `err=${updField.isError}`);

  const relRes = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.relations.create", {
      project_uid: projectUid,
      table_uid: assetTableUid,
      name: "VendorRel",
      target_table_uid: vendorTableUid,
      cardinality: "many_to_one",
      ...authExtras,
    }),
  );
  assertCheck(checks, "t138_tables_relations_create_mcp", !relRes.isError, `err=${relRes.isError}`);

  const valFormula = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.formulas.validate", {
      project_uid: projectUid,
      table_uid: assetTableUid,
      expression: `{${qtyFid}} * 12`,
      field_uid: formulaFid,
    }),
  );
  assertCheck(
    checks,
    "t138_tables_formulas_validate_mcp",
    !valFormula.isError && valFormula.payload?.data?.valid === true,
    `valid=${valFormula.payload?.data?.valid}`,
  );

  const setFormula = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.formulas.set", {
      project_uid: projectUid,
      table_uid: assetTableUid,
      field_uid: formulaFid,
      expression: `{${qtyFid}} * 12`,
      ...authExtras,
    }),
  );
  assertCheck(checks, "t138_tables_formulas_set_mcp", !setFormula.isError, `err=${setFormula.isError}`);

  const circFormula = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.formulas.set", {
      project_uid: projectUid,
      table_uid: assetTableUid,
      field_uid: formulaFid,
      expression: `{${formulaFid}} + 1`,
      ...authExtras,
    }),
  );
  assertCheck(checks, "t138_tables_circular_formula_rejected_mcp", circFormula.isError, `code=${circFormula.payload?.code}`);

  const viewCreate = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.views.create", {
      project_uid: projectUid,
      table_uid: assetTableUid,
      name: `View-${tag}`,
      view_type: "grid",
      ...authExtras,
    }),
  );
  assertCheck(checks, "t138_tables_views_create_mcp", !viewCreate.isError, `err=${viewCreate.isError}`);

  const restViews = await rest.listTableViews(projectUid, assetTableUid);
  const mcpViews = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.views.list", { project_uid: projectUid, table_uid: assetTableUid }),
  );
  assertCheck(
    checks,
    "t138_tables_views_list_parity",
    restViews.status === 200 &&
      !mcpViews.isError &&
      (restViews.json?.views?.length || 0) === (mcpViews.payload?.data?.views?.length || 0),
    `rest=${restViews.json?.views?.length} mcp=${mcpViews.payload?.data?.views?.length}`,
  );

  // records.batch + records.query + records.aggregate + autofill.run + export parity
  const batchRes = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.records.batch", {
      project_uid: projectUid,
      table_uid: assetTableUid,
      ops: [
        { op: "create", values: { [nameFid]: `NodeA-${tag}`, [qtyFid]: 3 } },
        { op: "create", values: { [nameFid]: `NodeB-${tag}`, [qtyFid]: 7 } },
      ],
      ...authExtras,
    }),
  );
  const createdRecUids = (batchRes.payload?.data?.created || batchRes.payload?.data?.results || [])
    .map((r) => r.record_uid)
    .filter(Boolean);
  assertCheck(checks, "t138_tables_records_batch_mcp", !batchRes.isError && createdRecUids.length === 2, `created=${createdRecUids.length}`);

  const restQuery = await rest.queryTableRecords(projectUid, assetTableUid, { limit: 20 });
  const mcpQuery = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.records.query", { project_uid: projectUid, table_uid: assetTableUid, limit: 20 }),
  );
  assertCheck(
    checks,
    "t138_tables_records_query_parity",
    restQuery.status === 200 &&
      !mcpQuery.isError &&
      (restQuery.json?.items?.length || 0) === (mcpQuery.payload?.data?.items?.length || 0) &&
      (mcpQuery.payload?.data?.items?.length || 0) === 2,
    `count=${mcpQuery.payload?.data?.items?.length}`,
  );

  const restAgg = await rest.aggregateTableRecords(projectUid, assetTableUid, { op: "sum", field_uid: qtyFid });
  const mcpAgg = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.records.aggregate", {
      project_uid: projectUid,
      table_uid: assetTableUid,
      op: "sum",
      field_uid: qtyFid,
    }),
  );
  assertCheck(
    checks,
    "t138_tables_records_aggregate_parity",
    restAgg.status === 200 &&
      !mcpAgg.isError &&
      canonicalJson(restAgg.json?.aggregate ?? restAgg.json) === canonicalJson(mcpAgg.payload?.data),
    `mcp_agg=${canonicalJson(mcpAgg.payload?.data)}`,
  );

  // Autofill strictly requires verified human approval: calling WITHOUT approval_uid MUST fail APPROVAL_REQUIRED
  const afUnapproved = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.autofill.run", {
      project_uid: projectUid,
      table_uid: cfg.autofillTableUid || assetTableUid,
      field_uid: cfg.autofillFieldUid || summaryFid,
      record_uids: [cfg.autofillRecordUid || createdRecUids[0]],
      mode: "manual",
    }),
  );
  assertCheck(
    checks,
    "t138_tables_autofill_unapproved_denied_mcp",
    afUnapproved.isError && afUnapproved.payload?.code === "APPROVAL_REQUIRED",
    `err=${afUnapproved.isError} code=${afUnapproved.payload?.code}`,
  );

  if (cfg.autofillTableUid && cfg.autofillFieldUid && cfg.autofillRecordUid && cfg.approvalUid) {
    const afRes = parseMcpToolResult(
      await mcp.callTool("nookrel.tables.autofill.run", {
        project_uid: projectUid,
        table_uid: cfg.autofillTableUid,
        field_uid: cfg.autofillFieldUid,
        record_uids: [cfg.autofillRecordUid],
        mode: "manual",
        approval_uid: cfg.approvalUid,
      }),
    );
    assertCheck(checks, "t138_tables_autofill_run_approved_mcp", !afRes.isError, `err=${afRes.isError} code=${afRes.payload?.code}`);
  }

  const restTblExp = await rest.exportTable(projectUid, assetTableUid, "csv");
  const mcpTblExp = parseMcpToolResult(
    await mcp.callTool("nookrel.tables.export", { project_uid: projectUid, table_uid: assetTableUid, format: "csv" }),
  );
  assertCheck(
    checks,
    "t138_tables_export_parity",
    restTblExp.status === 200 &&
      !mcpTblExp.isError &&
      (restTblExp.json?.export?.content ?? restTblExp.json?.content) === mcpTblExp.payload?.data?.content,
    `len=${mcpTblExp.payload?.data?.content?.length}`,
  );

  // Optional sensitive-column redaction parity check if a sensitive table UID is provided
  if (cfg.sensitiveTableUid) {
    const restSens = await rest.queryTableRecords(projectUid, cfg.sensitiveTableUid, { limit: 10 });
    const mcpSens = parseMcpToolResult(
      await mcp.callTool("nookrel.tables.records.query", {
        project_uid: projectUid,
        table_uid: cfg.sensitiveTableUid,
        limit: 10,
      }),
    );
    const restSensStr = canonicalJson(restSens.json?.items || []);
    const mcpSensStr = canonicalJson(mcpSens.payload?.data?.items || []);
    const restRedacted = canonicalJson(restSens.json?.redacted_field_uids || []);
    const mcpRedacted = canonicalJson(mcpSens.payload?.data?.redacted_field_uids || []);
    const leaked =
      cfg.sensitiveCanary && (restSensStr.includes(cfg.sensitiveCanary) || mcpSensStr.includes(cfg.sensitiveCanary));
    assertCheck(
      checks,
      "t138_tables_sensitive_redaction_parity",
      restSens.status === 200 &&
        !mcpSens.isError &&
        restSensStr === mcpSensStr &&
        restRedacted === mcpRedacted &&
        !leaked,
      `leaked=${Boolean(leaked)} redacted_match=${restRedacted === mcpRedacted}`,
    );
  }

  // =========================================================================
  // Group B: Headless Workbooks (14 tools) + Editable XLSX Export Parity
  // =========================================================================
  const wbCreate = parseMcpToolResult(
    await mcp.callTool("nookrel.workbooks.create", {
      project_uid: projectUid,
      name: `T138Wb-${tag}`,
      ...authExtras,
    }),
  );
  const wbUid = wbCreate.payload?.data?.workbook_uid || "";
  const sheetUid = wbCreate.payload?.data?.active_sheet_uid || "";
  let wbVer = wbCreate.payload?.data?.current_version ?? 1;
  assertCheck(checks, "t138_workbooks_create_mcp", !wbCreate.isError && Boolean(wbUid && sheetUid), `wb=${wbUid}`);

  const restWbList = await rest.listWorkbooks(projectUid, { limit: 50 });
  const mcpWbList = parseMcpToolResult(
    await mcp.callTool("nookrel.workbooks.list", { project_uid: projectUid, limit: 50 }),
  );
  const rWbUids = (restWbList.json?.items || restWbList.json?.workbooks || []).map((w) => w.workbook_uid).sort();
  const mWbUids = (mcpWbList.payload?.data?.items || mcpWbList.payload?.data?.workbooks || [])
    .map((w) => w.workbook_uid)
    .sort();
  assertCheck(
    checks,
    "t138_workbooks_list_parity",
    restWbList.status === 200 && !mcpWbList.isError && JSON.stringify(rWbUids) === JSON.stringify(mWbUids),
    `count=${mWbUids.length}`,
  );

  const shCreate = parseMcpToolResult(
    await mcp.callTool("nookrel.workbooks.sheets.create", {
      project_uid: projectUid,
      workbook_uid: wbUid,
      name: `Summary-${tag}`,
      ...authExtras,
    }),
  );
  wbVer = shCreate.payload?.data?.current_version ?? wbVer + 1;
  assertCheck(checks, "t138_workbooks_sheets_create_mcp", !shCreate.isError, `ver=${wbVer}`);

  const restSheets = await rest.listWorkbookSheets(projectUid, wbUid);
  const mcpSheets = parseMcpToolResult(
    await mcp.callTool("nookrel.workbooks.sheets.list", { project_uid: projectUid, workbook_uid: wbUid }),
  );
  assertCheck(
    checks,
    "t138_workbooks_sheets_list_parity",
    restSheets.status === 200 &&
      !mcpSheets.isError &&
      (restSheets.json?.sheets?.length || 0) === (mcpSheets.payload?.data?.sheets?.length || 0),
    `sheets=${mcpSheets.payload?.data?.sheets?.length}`,
  );

  const wbWrite = parseMcpToolResult(
    await mcp.callTool("nookrel.workbooks.ranges.write", {
      project_uid: projectUid,
      workbook_uid: wbUid,
      sheet_uid: sheetUid,
      range: "A1:C2",
      values: [
        ["Item", "Amount", "Double"],
        ["Alpha", 10, 0],
      ],
      expected_version: wbVer,
      ...authExtras,
    }),
  );
  wbVer = wbWrite.payload?.data?.version ?? wbVer + 1;
  assertCheck(checks, "t138_workbooks_ranges_write_mcp", !wbWrite.isError, `ver=${wbVer}`);

  const wbAppend = parseMcpToolResult(
    await mcp.callTool("nookrel.workbooks.ranges.append", {
      project_uid: projectUid,
      workbook_uid: wbUid,
      sheet_uid: sheetUid,
      rows: [["Beta", 25, 0]],
      expected_version: wbVer,
      ...authExtras,
    }),
  );
  wbVer = wbAppend.payload?.data?.version ?? wbVer + 1;
  assertCheck(checks, "t138_workbooks_ranges_append_mcp", !wbAppend.isError, `ver=${wbVer}`);

  const wbFmt = parseMcpToolResult(
    await mcp.callTool("nookrel.workbooks.ranges.format", {
      project_uid: projectUid,
      workbook_uid: wbUid,
      sheet_uid: sheetUid,
      range: "B2:B3",
      number_format: "#,##0.00",
      style: { bold: true },
      expected_version: wbVer,
      ...authExtras,
    }),
  );
  wbVer = wbFmt.payload?.data?.version ?? wbVer + 1;
  assertCheck(checks, "t138_workbooks_ranges_format_mcp", !wbFmt.isError, `ver=${wbVer}`);

  const wbForm = parseMcpToolResult(
    await mcp.callTool("nookrel.workbooks.ranges.formula", {
      project_uid: projectUid,
      workbook_uid: wbUid,
      sheet_uid: sheetUid,
      formulas: [
        { address: "C2", formula: "=B2*2" },
        { address: "C3", formula: "=B3*2" },
        { address: "B4", formula: "=SUM(B2:B3)" },
        { address: "C4", formula: "=SUM(C2:C3)" },
      ],
      expected_version: wbVer,
      ...authExtras,
    }),
  );
  wbVer = wbForm.payload?.data?.version ?? wbVer + 1;
  assertCheck(checks, "t138_workbooks_ranges_formula_mcp", !wbForm.isError, `ver=${wbVer}`);

  const wbRecalc = parseMcpToolResult(
    await mcp.callTool("nookrel.workbooks.recalc", {
      project_uid: projectUid,
      workbook_uid: wbUid,
      expected_version: wbVer,
      idempotency_key: `t138-recalc-${tag}`,
      ...authExtras,
    }),
  );
  wbVer = wbRecalc.payload?.data?.published_version ?? wbRecalc.payload?.data?.version ?? wbVer;
  assertCheck(checks, "t138_workbooks_recalc_mcp", !wbRecalc.isError, `ver=${wbVer}`);

  const restRange = await rest.readWorkbookRange(projectUid, wbUid, { sheet_uid: sheetUid, range: "B4:C4" });
  const mcpRange = parseMcpToolResult(
    await mcp.callTool("nookrel.workbooks.ranges.read", {
      project_uid: projectUid,
      workbook_uid: wbUid,
      sheet_uid: sheetUid,
      range: "B4:C4",
    }),
  );
  assertCheck(
    checks,
    "t138_workbooks_ranges_read_parity",
    restRange.status === 200 &&
      !mcpRange.isError &&
      canonicalJson(restRange.json?.range?.rows) === canonicalJson(mcpRange.payload?.data?.rows),
    `rows=${canonicalJson(mcpRange.payload?.data?.rows)}`,
  );

  const wbVerify = parseMcpToolResult(
    await mcp.callTool("nookrel.workbooks.verify", {
      project_uid: projectUid,
      workbook_uid: wbUid,
      fail_on_formula_errors: true,
    }),
  );
  assertCheck(
    checks,
    "t138_workbooks_verify_mcp",
    !wbVerify.isError && wbVerify.payload?.data?.ok === true,
    `ok=${wbVerify.payload?.data?.ok}`,
  );

  const wbSaveVer = parseMcpToolResult(
    await mcp.callTool("nookrel.workbooks.versions.save", {
      project_uid: projectUid,
      workbook_uid: wbUid,
      label: `snapshot-${tag}`,
      ...authExtras,
    }),
  );
  assertCheck(checks, "t138_workbooks_versions_save_mcp", !wbSaveVer.isError, `err=${wbSaveVer.isError}`);

  const restWbVers = await rest.listWorkbookVersions(projectUid, wbUid);
  const mcpWbVers = parseMcpToolResult(
    await mcp.callTool("nookrel.workbooks.versions.list", { project_uid: projectUid, workbook_uid: wbUid }),
  );
  assertCheck(
    checks,
    "t138_workbooks_versions_list_parity",
    restWbVers.status === 200 &&
      !mcpWbVers.isError &&
      (restWbVers.json?.versions?.length || 0) === (mcpWbVers.payload?.data?.versions?.length || 0),
    `count=${mcpWbVers.payload?.data?.versions?.length}`,
  );

  const restWbExp = await rest.exportWorkbook(projectUid, wbUid, { format: "xlsx" });
  const mcpWbExp = parseMcpToolResult(
    await mcp.callTool("nookrel.workbooks.export", {
      project_uid: projectUid,
      workbook_uid: wbUid,
      format: "xlsx",
    }),
  );
  const mcpXlsxB64 = mcpWbExp.payload?.data?.content_base64 || "";
  const restXlsxSha = restWbExp.json?.export?.sha256 || restWbExp.json?.sha256 || "";
  const mcpXlsxSha = mcpWbExp.payload?.data?.sha256 || "";
  const xlsxBytes = mcpXlsxB64 ? Buffer.from(mcpXlsxB64, "base64") : Buffer.alloc(0);
  const isZipMagic = xlsxBytes.length > 4 && xlsxBytes[0] === 0x50 && xlsxBytes[1] === 0x4b;
  if (cfg.saveMcpXlsx && xlsxBytes.length > 0) {
    fs.writeFileSync(cfg.saveMcpXlsx, xlsxBytes);
  }
  assertCheck(
    checks,
    "t138_workbooks_export_xlsx_parity",
    restWbExp.status === 200 &&
      !mcpWbExp.isError &&
      mcpWbExp.payload?.data?.calamine_verified === true &&
      isZipMagic &&
      Boolean(mcpXlsxSha) &&
      restXlsxSha === mcpXlsxSha,
    `sha_match=${restXlsxSha === mcpXlsxSha} bytes=${xlsxBytes.length}`,
  );

  // =========================================================================
  // Group C: Files (7 tools) + Live Revocation Denial on Download
  // =========================================================================
  const fName = `t138-file-${tag}.txt`;
  const v1Bytes = Buffer.from(`Nookrel T138 v1 ${tag}\n`, "utf8");
  const v2Bytes = Buffer.from(`Nookrel T138 v2 updated ${tag}\n`, "utf8");

  const up1 = parseMcpToolResult(
    await mcp.callTool("nookrel.files.upload.create", {
      project_uid: projectUid,
      file_name: fName,
      declared_mime: "text/plain",
      total_size_bytes: v1Bytes.length,
      ...authExtras,
    }),
  );
  const s1Uid = up1.payload?.data?.session_uid || "";
  assertCheck(checks, "t138_files_upload_create_v1_mcp", !up1.isError && Boolean(s1Uid), `sid=${s1Uid}`);

  const ch1 = parseMcpToolResult(
    await mcp.callTool("nookrel.files.upload.chunk", {
      project_uid: projectUid,
      session_uid: s1Uid,
      chunk_index: 0,
      content_base64: v1Bytes.toString("base64"),
    }),
  );
  assertCheck(checks, "t138_files_upload_chunk_v1_mcp", !ch1.isError, `err=${ch1.isError}`);

  const comp1 = parseMcpToolResult(
    await mcp.callTool("nookrel.files.upload.complete", {
      project_uid: projectUid,
      session_uid: s1Uid,
    }),
  );
  const fileUid = comp1.payload?.data?.file_uid || "";
  const fileV1Uid = comp1.payload?.data?.version_uid || "";
  assertCheck(
    checks,
    "t138_files_upload_complete_v1_mcp",
    !comp1.isError && Boolean(fileUid && fileV1Uid) && comp1.payload?.data?.version_no === 1,
    `file=${fileUid}`,
  );

  // Upload v2 on same file_uid via MCP
  const up2 = parseMcpToolResult(
    await mcp.callTool("nookrel.files.upload.create", {
      project_uid: projectUid,
      target_file_uid: fileUid,
      file_name: fName,
      declared_mime: "text/plain",
      total_size_bytes: v2Bytes.length,
      ...authExtras,
    }),
  );
  const s2Uid = up2.payload?.data?.session_uid || "";
  await mcp.callTool("nookrel.files.upload.chunk", {
    project_uid: projectUid,
    session_uid: s2Uid,
    chunk_index: 0,
    content_base64: v2Bytes.toString("base64"),
  });
  const comp2 = parseMcpToolResult(
    await mcp.callTool("nookrel.files.upload.complete", { project_uid: projectUid, session_uid: s2Uid }),
  );
  assertCheck(
    checks,
    "t138_files_upload_v2_mcp",
    !comp2.isError && comp2.payload?.data?.version_no === 2,
    `ver=${comp2.payload?.data?.version_no}`,
  );

  // files.list + files.versions + files.parse_status + byte-exact download parity (v2 + immutable v1)
  const restFList = await rest.listFiles(projectUid, { limit: 50 });
  const mcpFList = parseMcpToolResult(
    await mcp.callTool("nookrel.files.list", { project_uid: projectUid, limit: 50 }),
  );
  assertCheck(
    checks,
    "t138_files_list_parity",
    restFList.status === 200 &&
      !mcpFList.isError &&
      (restFList.json?.items || []).some((f) => f.file_uid === fileUid) &&
      (mcpFList.payload?.data?.items || []).some((f) => f.file_uid === fileUid),
    `file=${fileUid}`,
  );

  const restFVers = await rest.listFileVersions(projectUid, fileUid);
  const mcpFVers = parseMcpToolResult(
    await mcp.callTool("nookrel.files.versions", { project_uid: projectUid, file_uid: fileUid }),
  );
  assertCheck(
    checks,
    "t138_files_versions_parity",
    restFVers.status === 200 &&
      !mcpFVers.isError &&
      (restFVers.json?.versions?.length || 0) >= 2 &&
      (restFVers.json?.versions?.length || 0) === (mcpFVers.payload?.data?.versions?.length || 0),
    `count=${mcpFVers.payload?.data?.versions?.length}`,
  );

  const restParse = await rest.getFileParseStatus(projectUid, fileUid);
  const mcpParse = parseMcpToolResult(
    await mcp.callTool("nookrel.files.parse_status", { project_uid: projectUid, file_uid: fileUid }),
  );
  assertCheck(
    checks,
    "t138_files_parse_status_parity",
    restParse.status === 200 &&
      !mcpParse.isError &&
      (restParse.json?.parse?.parse_status ?? restParse.json?.parse_status) === mcpParse.payload?.data?.parse_status,
    `status=${mcpParse.payload?.data?.parse_status}`,
  );

  const restDlV2 = await rest.downloadFile(projectUid, fileUid);
  const mcpDlV2 = parseMcpToolResult(
    await mcp.callTool("nookrel.files.download", { project_uid: projectUid, file_uid: fileUid }),
  );
  const mcpV2Bytes = Buffer.from(mcpDlV2.payload?.data?.content_base64 || "", "base64");
  const mcpDlV1 = parseMcpToolResult(
    await mcp.callTool("nookrel.files.download", {
      project_uid: projectUid,
      file_uid: fileUid,
      version_uid: fileV1Uid,
    }),
  );
  const mcpV1Bytes = Buffer.from(mcpDlV1.payload?.data?.content_base64 || "", "base64");
  assertCheck(
    checks,
    "t138_files_download_v2_and_immutable_v1_parity",
    restDlV2.status === 200 &&
      !mcpDlV2.isError &&
      !mcpDlV1.isError &&
      Buffer.compare(restDlV2.bytes, v2Bytes) === 0 &&
      Buffer.compare(mcpV2Bytes, v2Bytes) === 0 &&
      Buffer.compare(mcpV1Bytes, v1Bytes) === 0,
    `v2_len=${mcpV2Bytes.length} v1_len=${mcpV1Bytes.length}`,
  );

  if (cfg.revokedToken) {
    const revMcp = new NookrelMcpClient({ baseUrl, token: cfg.revokedToken });
    const revDl = await revMcp.callTool("nookrel.files.download", { project_uid: projectUid, file_uid: fileUid });
    assertCheck(
      checks,
      "t138_files_download_revoked_token_rejected",
      revDl.status === 401 || revDl.status === 403,
      `status=${revDl.status}`,
    );
  }

  // =========================================================================
  // Group D: Execution & Recovery (9 tools)
  // =========================================================================
  const mcpPlanCreate = parseMcpToolResult(
    await mcp.callTool("nookrel.plans.create", {
      project_uid: projectUid,
      title: `T138 MCP Plan ${tag}`,
      items: [
        {
          resource_kind: "task",
          action_kind: "create",
          payload: { title: `Deferred MCP Task ${tag}` },
          risk_level: "low",
          summary: "Deferred pending human approval",
        },
      ],
    }),
  );
  const planUid = mcpPlanCreate.payload?.data?.plan_uid || "";
  assertCheck(checks, "t138_plans_create_mcp", !mcpPlanCreate.isError && Boolean(planUid), `plan=${planUid}`);

  const mcpPlanSubmit = parseMcpToolResult(
    await mcp.callTool("nookrel.plans.submit", { project_uid: projectUid, plan_uid: planUid }),
  );
  const aprUid = mcpPlanSubmit.payload?.data?.approval_uid || mcpPlanSubmit.payload?.data?.approval?.approval_uid || "";
  assertCheck(checks, "t138_plans_submit_mcp", !mcpPlanSubmit.isError && Boolean(aprUid), `apr=${aprUid}`);

  const restApr = await rest.getApprovalStatus(projectUid, aprUid);
  const mcpApr = parseMcpToolResult(
    await mcp.callTool("nookrel.approvals.get", { project_uid: projectUid, approval_uid: aprUid }),
  );
  assertCheck(
    checks,
    "t138_approvals_get_readonly_parity",
    restApr.status === 200 &&
      !mcpApr.isError &&
      restApr.json?.approval?.status === "pending" &&
      mcpApr.payload?.data?.status === "pending",
    `status=${mcpApr.payload?.data?.status}`,
  );

  const restResVers = await rest.listResourceVersions(projectUid, "file", fileUid);
  const mcpResVers = parseMcpToolResult(
    await mcp.callTool("nookrel.resources.versions", {
      project_uid: projectUid,
      kind: "file",
      resource_uid: fileUid,
    }),
  );
  assertCheck(
    checks,
    "t138_resources_versions_parity",
    restResVers.status === 200 &&
      !mcpResVers.isError &&
      (restResVers.json?.versions?.length || 0) === (mcpResVers.payload?.data?.versions?.length || 0) &&
      (mcpResVers.payload?.data?.versions?.length || 0) >= 2,
    `count=${mcpResVers.payload?.data?.versions?.length}`,
  );

  // Optional live run queries (paginated steps + expiring result_ref, cancel, retry, approval-gated request_restore)
  if (cfg.runUid) {
    const restRun = await rest.getRunStatus(projectUid, cfg.runUid, {
      step_limit: 1,
      create_result_ref: true,
      result_ref_ttl_secs: 120,
    });
    const mcpRun = parseMcpToolResult(
      await mcp.callTool("nookrel.runs.get", {
        project_uid: projectUid,
        run_uid: cfg.runUid,
        step_limit: 1,
        create_result_ref: true,
        result_ref_ttl_secs: 120,
      }),
    );
    const refUid = mcpRun.payload?.data?.result_ref_uid || restRun.json?.result_ref_uid || "";
    assertCheck(
      checks,
      "t138_runs_get_paginated_parity",
      restRun.status === 200 &&
        !mcpRun.isError &&
        Array.isArray(mcpRun.payload?.data?.steps) &&
        mcpRun.payload.data.steps.length <= 1,
      `steps=${mcpRun.payload?.data?.steps?.length}`,
    );
    if (refUid) {
      const restRef = await rest.getResultRef(refUid);
      const mcpRef = parseMcpToolResult(await mcp.callTool("nookrel.result_refs.get", { ref_uid: refUid }));
      assertCheck(
        checks,
        "t138_result_refs_get_parity",
        restRef.status === 200 && !mcpRef.isError && Boolean(mcpRef.payload?.data?.ref_uid),
        `ref=${refUid}`,
      );
    }

    const mcpRestore = parseMcpToolResult(
      await mcp.callTool("nookrel.runs.request_restore", {
        project_uid: projectUid,
        run_uid: cfg.restoreRunUid || cfg.runUid,
        reason: `T138 MCP restore request ${tag}`,
      }),
    );
    const rr = mcpRestore.payload?.data;
    assertCheck(
      checks,
      "t138_runs_request_restore_approval_gated_zero_direct_mutation",
      !mcpRestore.isError &&
        rr?.direct_mutation_performed === false &&
        rr?.approval_status === "pending" &&
        Boolean(rr?.restore_plan_uid && rr?.approval_uid),
      `direct=${rr?.direct_mutation_performed} apr=${rr?.approval_status}`,
    );
  }

  if (cfg.cancelRunUid) {
    const c1 = parseMcpToolResult(
      await mcp.callTool("nookrel.runs.cancel", { project_uid: projectUid, run_uid: cfg.cancelRunUid }),
    );
    const c2 = parseMcpToolResult(
      await mcp.callTool("nookrel.runs.cancel", { project_uid: projectUid, run_uid: cfg.cancelRunUid }),
    );
    assertCheck(
      checks,
      "t138_runs_cancel_idempotent_mcp",
      !c1.isError && !c2.isError && c2.payload?.data?.already_canceled === true,
      `already=${c2.payload?.data?.already_canceled}`,
    );
  }

  if (cfg.retryRunUid) {
    const rk = `t138-retry-${crypto.randomUUID()}`;
    const r1 = parseMcpToolResult(
      await mcp.callTool("nookrel.runs.retry", {
        project_uid: projectUid,
        run_uid: cfg.retryRunUid,
        idempotency_key: rk,
      }),
    );
    const r2 = parseMcpToolResult(
      await mcp.callTool("nookrel.runs.retry", {
        project_uid: projectUid,
        run_uid: cfg.retryRunUid,
        idempotency_key: rk,
      }),
    );
    assertCheck(
      checks,
      "t138_runs_retry_idempotent_mcp",
      !r1.isError && !r2.isError && r2.payload?.data?.idempotent_replay === true,
      `replay=${r2.payload?.data?.idempotent_replay}`,
    );
  }

  await mcp.disconnect();

  // Optional official @modelcontextprotocol/sdk T138 roundtrip
  let sdkSummary = null;
  if (cfg.useSdk) {
    sdkSummary = await verifyWithOfficialSdkT138({
      baseUrl,
      mcpToken: cfg.mcpToken,
      projectUid,
    });
    assertCheck(
      checks,
      "t138_official_sdk_roundtrip",
      sdkSummary.sdk_t138_verified,
      JSON.stringify(sdkSummary),
    );
  }

  return {
    ok: true,
    base_url: baseUrl,
    project_uid: projectUid,
    mcp_token_redacted: redactSecret(cfg.mcpToken),
    rest_token_redacted: redactSecret(cfg.restToken),
    workbook_xlsx_sha256: mcpXlsxSha,
    sdk: sdkSummary,
    total_checks: checks.length,
    checks,
  };
}

/**
 * Runs the full T135 live Remote MCP Streamable HTTP verification matrix.
 *
 * @param {{
 *   baseUrl: string;
 *   token: string;
 *   restToken?: string;
 *   modelKey?: string;
 *   revokedToken?: string;
 *   expiredToken?: string;
 *   hiddenTool?: string;
 *   useSdk?: boolean;
 * }} cfg
 */
export async function verifyT135(cfg) {
  if (!cfg.token) {
    throw new Error("Missing MCP Bearer token (--token or NK_MCP_TOKEN)");
  }
  const client = new NookrelMcpClient({ baseUrl: cfg.baseUrl, token: cfg.token });
  const checks = [];

  // 1. Auth & channel-isolation matrix + RFC 9728 WWW-Authenticate on 401
  const noAuth = await client.postRpc(
    { jsonrpc: "2.0", id: 9001, method: "tools/list", params: {} },
    { token: null, preserveSession: true },
  );
  assertCheck(
    checks,
    "t135_missing_bearer_401_www_auth",
    noAuth.status === 401 &&
      String(noAuth.headers["www-authenticate"] || "").includes("resource_metadata=") &&
      String(noAuth.headers["www-authenticate"] || "").includes("/.well-known/oauth-protected-resource"),
    `status=${noAuth.status} www-auth=${noAuth.headers["www-authenticate"]}`,
  );

  const badTok = await client.postRpc(
    { jsonrpc: "2.0", id: 9002, method: "tools/list", params: {} },
    { token: `invalid-${crypto.randomUUID()}`, preserveSession: true },
  );
  assertCheck(checks, "t135_invalid_bearer_401", badTok.status === 401, `status=${badTok.status}`);

  const cookieOnly = await client.postRpc(
    { jsonrpc: "2.0", id: 9003, method: "tools/list", params: {} },
    {
      token: null,
      extraHeaders: { Cookie: "nookrel_session=synthetic-cookie-must-not-work" },
      preserveSession: true,
    },
  );
  assertCheck(
    checks,
    "t135_web_cookie_rejected",
    cookieOnly.status === 403 || cookieOnly.status === 401,
    `status=${cookieOnly.status} code=${cookieOnly.json?.code}`,
  );

  if (cfg.restToken) {
    const restRes = await client.postRpc(
      { jsonrpc: "2.0", id: 9004, method: "tools/list", params: {} },
      { token: cfg.restToken, preserveSession: true },
    );
    assertCheck(
      checks,
      "t135_rest_token_on_mcp_403_channel_mismatch",
      restRes.status === 403 && restRes.json?.code === "CHANNEL_MISMATCH",
      `status=${restRes.status} code=${restRes.json?.code}`,
    );
  }
  if (cfg.modelKey) {
    const mkRes = await client.postRpc(
      { jsonrpc: "2.0", id: 9005, method: "tools/list", params: {} },
      { token: cfg.modelKey, preserveSession: true },
    );
    assertCheck(
      checks,
      "t135_model_key_on_mcp_403_channel_mismatch",
      mkRes.status === 403 && mkRes.json?.code === "CHANNEL_MISMATCH",
      `status=${mkRes.status} code=${mkRes.json?.code}`,
    );
  }
  if (cfg.revokedToken) {
    const revRes = await client.postRpc(
      { jsonrpc: "2.0", id: 9006, method: "tools/list", params: {} },
      { token: cfg.revokedToken, preserveSession: true },
    );
    assertCheck(checks, "t135_revoked_token_401", revRes.status === 401, `status=${revRes.status}`);
  }
  if (cfg.expiredToken) {
    const expRes = await client.postRpc(
      { jsonrpc: "2.0", id: 9007, method: "tools/list", params: {} },
      { token: cfg.expiredToken, preserveSession: true },
    );
    assertCheck(checks, "t135_expired_token_401", expRes.status === 401, `status=${expRes.status}`);
  }

  // 2. Legacy initialize protocol negotiation per mcp.json (MUST negotiate <= 2025-11-25, NEVER 2026-07-28!)
  const initRes = await client.initialize("2026-07-28");
  const negotiatedVersion = initRes.json?.result?.protocolVersion;
  assertCheck(
    checks,
    "t135_initialize_200_max_2025_11_25",
    initRes.status === 200 &&
      negotiatedVersion === "2025-11-25" &&
      negotiatedVersion !== "2026-07-28" &&
      Boolean(client.sessionId),
    `status=${initRes.status} negotiated=${negotiatedVersion} sid=${client.sessionId}`,
  );
  const firstSessionId = client.sessionId;

  const initNotif = await client.sendInitialized();
  assertCheck(
    checks,
    "t135_initialized_notification_ok",
    initNotif.status === 202 || initNotif.status === 200,
    `status=${initNotif.status}`,
  );

  // Header-based 2026-07-28 supported via MCP-Protocol-Version + _meta; invalid version rejected 400
  const v2026List = await client.listTools(
    { _meta: { clientCheck: "v2026" } },
    { protocolVersion: "2026-07-28", locale: "en" },
  );
  assertCheck(
    checks,
    "t135_protocol_2026_07_28_header_ok",
    v2026List.status === 200 && Array.isArray(v2026List.json?.result?.tools),
    `status=${v2026List.status}`,
  );

  const badProto = await client.listTools({}, { protocolVersion: "1999-01-01" });
  assertCheck(checks, "t135_invalid_protocol_400", badProto.status === 400, `status=${badProto.status}`);

  // 3. Bilingual tools/list (zh-CN vs en) + invariant names + cursor pagination
  const toolsZh = await client.listTools({}, { locale: "zh-CN" });
  const toolsEn = await client.listTools({}, { locale: "en" });
  const listZh = toolsZh.json?.result?.tools || [];
  const listEn = toolsEn.json?.result?.tools || [];
  const namesZh = listZh.map((t) => t.name);
  const namesEn = listEn.map((t) => t.name);
  assertCheck(
    checks,
    "t135_bilingual_tool_names_invariant",
    toolsZh.status === 200 &&
      toolsEn.status === 200 &&
      namesZh.length >= 1 &&
      JSON.stringify(namesZh) === JSON.stringify(namesEn) &&
      namesZh.includes("nookrel.diag.progress_probe"),
    `count=${namesZh.length} names=${namesZh.join(",")}`,
  );
  const probeZh = listZh.find((t) => t.name === "nookrel.diag.progress_probe");
  const probeEn = listEn.find((t) => t.name === "nookrel.diag.progress_probe");
  assertCheck(
    checks,
    "t135_bilingual_descriptions_localized",
    Boolean(probeZh?.description && probeEn?.description) &&
      probeZh.description !== probeEn.description &&
      /[\u4e00-\u9fff]/.test(probeZh.description),
    `zh="${probeZh?.description}" en="${probeEn?.description}"`,
  );

  // Cursor pagination over tools/list (limit=2)
  const pagedNames = new Set();
  let cursor = undefined;
  let pageCount = 0;
  while (pageCount < 100) {
    const params = cursor ? { cursor, limit: 2 } : { limit: 2 };
    const pg = await client.listTools(params, { locale: "en" });
    assertCheck(checks, `t135_tools_page_${pageCount + 1}_200`, pg.status === 200, `status=${pg.status}`);
    const pageTools = pg.json?.result?.tools || [];
    assertCheck(checks, `t135_tools_page_${pageCount + 1}_bound`, pageTools.length <= 2, `len=${pageTools.length}`);
    for (const t of pageTools) {
      assertCheck(checks, `t135_tools_no_dup_${t.name}`, !pagedNames.has(t.name), `dup=${t.name}`);
      pagedNames.add(t.name);
    }
    cursor = pg.json?.result?.nextCursor;
    pageCount += 1;
    if (!cursor) break;
  }
  assertCheck(
    checks,
    "t135_tools_pagination_complete",
    pagedNames.size === namesEn.length,
    `paged=${pagedNames.size} full=${namesEn.length}`,
  );

  // 4. Hidden unauthorized tool check + direct tools/call denial
  const candidateHidden = [
    cfg.hiddenTool,
    "nookrel.diag.workbooks_probe",
    "nookrel.diag.files_probe",
    "nookrel.diag.tables_probe",
    "nookrel.diag.tasks_probe",
  ].filter(Boolean);
  const hiddenTool = candidateHidden.find((name) => !namesEn.includes(name));
  if (hiddenTool) {
    const deniedCall = await client.callTool(hiddenTool, {}, undefined, { locale: "en" });
    const deniedOk =
      deniedCall.status === 403 ||
      deniedCall.json?.result?.isError === true ||
      Boolean(deniedCall.json?.error);
    assertCheck(
      checks,
      "t135_hidden_tool_direct_call_denied",
      deniedOk,
      `tool=${hiddenTool} status=${deniedCall.status} isError=${deniedCall.json?.result?.isError}`,
    );
  }

  // 5. Streaming notifications/progress via nookrel.diag.progress_probe
  const progressToken = `prog-${crypto.randomUUID().slice(0, 8)}`;
  const progCall = await client.callTool(
    "nookrel.diag.progress_probe",
    { steps: 4, step_delay_ms: 20, label: "t135-progress" },
    { progressToken },
    { locale: "en" },
  );
  const progressNotifs = progCall.events.filter(
    (ev) => ev?.method === "notifications/progress" && ev?.params?.progressToken === progressToken,
  );
  assertCheck(
    checks,
    "t135_progress_notifications_streamed",
    progCall.status === 200 &&
      progCall.json?.result?.isError !== true &&
      progressNotifs.length >= 2,
    `status=${progCall.status} progress_events=${progressNotifs.length}`,
  );

  // 6. Cooperative cancellation via notifications/cancelled
  const cancelRpcId = client.nextId();
  const inflightPromise = client.callTool(
    "nookrel.diag.progress_probe",
    { steps: 15, step_delay_ms: 120, label: "t135-cancel" },
    { progressToken: `cancel-${cancelRpcId}` },
    { rpcId: cancelRpcId, locale: "en" },
  );
  await new Promise((r) => setTimeout(r, 140));
  const cancelNotif = await client.cancelRequest(cancelRpcId, "t135-user-cancelled");
  assertCheck(
    checks,
    "t135_cancel_notification_accepted",
    cancelNotif.status === 202 || cancelNotif.status === 200,
    `status=${cancelNotif.status}`,
  );
  const canceledResult = await inflightPromise;
  const cancelPayloadStr = JSON.stringify(canceledResult.json || {});
  assertCheck(
    checks,
    "t135_inflight_call_cancelled_cooperatively",
    canceledResult.status === 200 &&
      (canceledResult.json?.result?.isError === true ||
        cancelPayloadStr.toLowerCase().includes("cancel") ||
        canceledResult.events.length < 16),
    `status=${canceledResult.status} events=${canceledResult.events.length}`,
  );

  // 7. Disconnect (DELETE /mcp) -> Reconnect (fresh session)
  const disc = await client.disconnect();
  assertCheck(
    checks,
    "t135_disconnect_ok",
    disc.status === 204 || disc.status === 200,
    `status=${disc.status}`,
  );
  const reinit = await client.initialize("2025-11-25");
  assertCheck(
    checks,
    "t135_reconnect_new_session_200",
    reinit.status === 200 &&
      Boolean(client.sessionId) &&
      client.sessionId !== firstSessionId,
    `status=${reinit.status} new_sid=${client.sessionId}`,
  );
  await client.sendInitialized();
  const afterReconnect = await client.listTools({}, { locale: "zh-CN" });
  assertCheck(
    checks,
    "t135_reconnect_tools_list_200",
    afterReconnect.status === 200 &&
      (afterReconnect.json?.result?.tools || []).some((t) => t.name === "nookrel.diag.progress_probe"),
    `status=${afterReconnect.status}`,
  );
  await client.disconnect();

  // 8. Optional official @modelcontextprotocol/sdk roundtrip
  let sdkSummary = null;
  if (cfg.useSdk) {
    sdkSummary = await verifyWithOfficialSdk(cfg);
    assertCheck(
      checks,
      "t135_official_sdk_roundtrip",
      sdkSummary.sdk_verified && sdkSummary.has_progress_probe && !sdkSummary.call_is_error,
      JSON.stringify(sdkSummary),
    );
  }

  return {
    ok: true,
    base_url: client.baseUrl,
    token_redacted: redactSecret(cfg.token),
    negotiated_protocol_version: negotiatedVersion,
    sdk: sdkSummary,
    total_checks: checks.length,
    checks,
  };
}

function parseCliArgs(argv) {
  const args = {
    baseUrl: process.env.NK_BASE_URL || "http://127.0.0.1:18080",
    token: process.env.NK_MCP_TOKEN || "",
    restToken: process.env.NK_REST_TOKEN || "",
    modelKey: process.env.NK_MODEL_KEY || "",
    revokedToken: process.env.NK_REVOKED_TOKEN || "",
    expiredToken: process.env.NK_EXPIRED_TOKEN || "",
    hiddenTool: process.env.NK_HIDDEN_TOOL || "",
    locale: process.env.NK_LOCALE || "zh-CN",
    verifyT135: false,
    verifyT136: false,
    verifyT137: false,
    verifyT138: false,
    projectUid: process.env.NK_PROJECT_UID || "",
    unauthorizedProjectUid: process.env.NK_UNAUTHORIZED_PROJECT_UID || "",
    ownerUserUid: process.env.NK_OWNER_USER_UID || "",
    agentTaskUid: process.env.NK_AGENT_TASK_UID || "",
    preauthUid: process.env.NK_PREAUTH_UID || "",
    approvalUid: process.env.NK_APPROVAL_UID || "",
    unapprovedToken: process.env.NK_UNAPPROVED_MCP_TOKEN || "",
    unapprovedRestToken: process.env.NK_UNAPPROVED_REST_TOKEN || "",
    sensitiveTableUid: process.env.NK_SENSITIVE_TABLE_UID || "",
    sensitiveCanary: process.env.NK_SENSITIVE_CANARY || "",
    autofillTableUid: process.env.NK_AUTOFILL_TABLE_UID || "",
    autofillFieldUid: process.env.NK_AUTOFILL_FIELD_UID || "",
    autofillRecordUid: process.env.NK_AUTOFILL_RECORD_UID || "",
    runUid: process.env.NK_RUN_UID || "",
    cancelRunUid: process.env.NK_CANCEL_RUN_UID || "",
    retryRunUid: process.env.NK_RETRY_RUN_UID || "",
    restoreRunUid: process.env.NK_RESTORE_RUN_UID || "",
    saveMcpXlsx: process.env.NK_SAVE_MCP_XLSX || "",
    username: process.env.NK_USERNAME || "",
    password: process.env.NK_PASSWORD || "",
    clientId: process.env.NK_OAUTH_CLIENT_ID || "",
    linkedAgentUid: process.env.NK_AGENT_UID || "",
    redirectUri: process.env.NK_OAUTH_REDIRECT_URI || "http://127.0.0.1:19999/oauth-cb",
    scope: process.env.NK_OAUTH_SCOPE || "mcp:read mcp:write",
    useSdk: false,
    tool: "",
    toolArgs: "{}",
    help: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--help" || a === "-h") args.help = true;
    else if (a === "--verify-t135") args.verifyT135 = true;
    else if (a === "--verify-t136") args.verifyT136 = true;
    else if (a === "--verify-t137") args.verifyT137 = true;
    else if (a === "--verify-t138") args.verifyT138 = true;
    else if (a === "--use-sdk") args.useSdk = true;
    else if (a === "--base-url" && argv[i + 1]) args.baseUrl = argv[++i];
    else if (a === "--token" && argv[i + 1]) args.token = argv[++i];
    else if (a === "--rest-token" && argv[i + 1]) args.restToken = argv[++i];
    else if (a === "--project-uid" && argv[i + 1]) args.projectUid = argv[++i];
    else if (a === "--unauthorized-project-uid" && argv[i + 1]) args.unauthorizedProjectUid = argv[++i];
    else if (a === "--owner-user-uid" && argv[i + 1]) args.ownerUserUid = argv[++i];
    else if (a === "--agent-task-uid" && argv[i + 1]) args.agentTaskUid = argv[++i];
    else if (a === "--preauth-uid" && argv[i + 1]) args.preauthUid = argv[++i];
    else if (a === "--approval-uid" && argv[i + 1]) args.approvalUid = argv[++i];
    else if (a === "--unapproved-token" && argv[i + 1]) args.unapprovedToken = argv[++i];
    else if (a === "--unapproved-rest-token" && argv[i + 1]) args.unapprovedRestToken = argv[++i];
    else if (a === "--sensitive-table-uid" && argv[i + 1]) args.sensitiveTableUid = argv[++i];
    else if (a === "--sensitive-canary" && argv[i + 1]) args.sensitiveCanary = argv[++i];
    else if (a === "--autofill-table-uid" && argv[i + 1]) args.autofillTableUid = argv[++i];
    else if (a === "--autofill-field-uid" && argv[i + 1]) args.autofillFieldUid = argv[++i];
    else if (a === "--autofill-record-uid" && argv[i + 1]) args.autofillRecordUid = argv[++i];
    else if (a === "--run-uid" && argv[i + 1]) args.runUid = argv[++i];
    else if (a === "--cancel-run-uid" && argv[i + 1]) args.cancelRunUid = argv[++i];
    else if (a === "--retry-run-uid" && argv[i + 1]) args.retryRunUid = argv[++i];
    else if (a === "--restore-run-uid" && argv[i + 1]) args.restoreRunUid = argv[++i];
    else if (a === "--save-mcp-xlsx" && argv[i + 1]) args.saveMcpXlsx = argv[++i];
    else if (a === "--model-key" && argv[i + 1]) args.modelKey = argv[++i];
    else if (a === "--revoked-token" && argv[i + 1]) args.revokedToken = argv[++i];
    else if (a === "--expired-token" && argv[i + 1]) args.expiredToken = argv[++i];
    else if (a === "--hidden-tool" && argv[i + 1]) args.hiddenTool = argv[++i];
    else if (a === "--username" && argv[i + 1]) args.username = argv[++i];
    else if (a === "--password" && argv[i + 1]) args.password = argv[++i];
    else if (a === "--client-id" && argv[i + 1]) args.clientId = argv[++i];
    else if (a === "--agent-uid" && argv[i + 1]) args.linkedAgentUid = argv[++i];
    else if (a === "--redirect-uri" && argv[i + 1]) args.redirectUri = argv[++i];
    else if (a === "--scope" && argv[i + 1]) args.scope = argv[++i];
    else if (a === "--locale" && argv[i + 1]) args.locale = argv[++i];
    else if (a === "--tool" && argv[i + 1]) args.tool = argv[++i];
    else if (a === "--args" && argv[i + 1]) args.toolArgs = argv[++i];
  }
  return args;
}

async function main() {
  const args = parseCliArgs(process.argv.slice(2));
  if (args.help) {
    console.log(`Nookrel Standalone Remote MCP Streamable HTTP & OAuth 2.1 Client (EC-17 / EC-18)
Options:
  --base-url <url>        Server origin (default: $NK_BASE_URL or http://127.0.0.1:18080)
  --token <bearer>        Dedicated MCP Bearer token (default: $NK_MCP_TOKEN)
  --verify-t135           Run T135 live Remote MCP Streamable HTTP verification suite
  --verify-t136           Run T136 live OAuth 2.1 + PKCE + Rotation/Reuse/Revocation suite
  --verify-t137           Run T137 dual-channel REST vs MCP parity suite (20 collab tools)
  --verify-t138           Run T138 dual-channel REST vs MCP parity suite (45 data/exec tools)
  --use-sdk               Also verify via official @modelcontextprotocol/sdk Client
  --save-mcp-xlsx <path>  Optional path to write MCP-exported XLSX for Excel verification
  --run-uid <uid>         Optional run UID for T138 paginated run + result_ref + restore check
  --cancel-run-uid <uid>  Optional cancelable run UID for T138 idempotent cancel check
  --retry-run-uid <uid>   Optional retryable run UID for T138 idempotent retry check
  --restore-run-uid <uid> Optional run UID for T138 approval-gated restore request check
  --sensitive-table-uid <uid> Optional table UID with sensitive column for redaction parity
  --sensitive-canary <str> Optional sensitive value canary that MUST NOT leak
  --project-uid <uid>     Target authorized project UID for T137 parity ($NK_PROJECT_UID)
  --unauthorized-project-uid <uid> Optional unauthorized project UID for 404 parity
  --owner-user-uid <uid>  Optional owner user UID for project creation request parity
  --agent-task-uid <uid>  Optional Agent-assigned task UID for 409 delivery-flow parity
  --preauth-uid <uid>     Optional pre-auth policy UID for write operations
  --approval-uid <uid>    Optional approval UID for write operations
  --username <id>         Human delegator username for T136 consent step ($NK_USERNAME)
  --password <pw>         Human delegator password for T136 consent step ($NK_PASSWORD)
  --client-id <id>        Optional pre-registered OAuth client_id ($NK_OAUTH_CLIENT_ID)
  --agent-uid <uid>       Optional bound Agent UID for OAuth client registration ($NK_AGENT_UID)
  --redirect-uri <uri>    OAuth callback URI (default: http://127.0.0.1:19999/oauth-cb)
  --scope <scopes>        Space-separated OAuth scopes (default: "mcp:read mcp:write")
  --rest-token <tok>      Optional REST token to verify 403 CHANNEL_MISMATCH on /mcp
  --model-key <tok>       Optional model API key to verify 403 CHANNEL_MISMATCH
  --revoked-token <tok>   Optional revoked MCP token to verify 401
  --expired-token <tok>   Optional expired MCP token to verify 401
  --hidden-tool <name>    Optional unauthorized tool name to verify hiding + direct-call deny
  --locale <zh-CN|en>     Locale header for ad-hoc calls
  --tool <name>           Invoke a single MCP tool after initialize
  --args <json>           JSON arguments for --tool`);
    return;
  }

  if (args.verifyT138) {
    const res = await verifyT138({
      baseUrl: args.baseUrl,
      mcpToken: args.token,
      restToken: args.restToken,
      projectUid: args.projectUid || undefined,
      preauthUid: args.preauthUid || undefined,
      approvalUid: args.approvalUid || undefined,
      revokedToken: args.revokedToken || undefined,
      sensitiveTableUid: args.sensitiveTableUid || undefined,
      sensitiveCanary: args.sensitiveCanary || undefined,
      autofillTableUid: args.autofillTableUid || undefined,
      autofillFieldUid: args.autofillFieldUid || undefined,
      autofillRecordUid: args.autofillRecordUid || undefined,
      runUid: args.runUid || undefined,
      cancelRunUid: args.cancelRunUid || undefined,
      retryRunUid: args.retryRunUid || undefined,
      restoreRunUid: args.restoreRunUid || undefined,
      saveMcpXlsx: args.saveMcpXlsx || undefined,
      useSdk: args.useSdk,
    });
    console.log(JSON.stringify(res, null, 2));
    return;
  }

  if (args.verifyT137) {
    const res = await verifyT137({
      baseUrl: args.baseUrl,
      mcpToken: args.token,
      restToken: args.restToken,
      projectUid: args.projectUid || undefined,
      unauthorizedProjectUid: args.unauthorizedProjectUid || undefined,
      ownerUserUid: args.ownerUserUid || undefined,
      agentTaskUid: args.agentTaskUid || undefined,
      preauthUid: args.preauthUid || undefined,
      approvalUid: args.approvalUid || undefined,
      unapprovedToken: args.unapprovedToken || undefined,
      unapprovedRestToken: args.unapprovedRestToken || undefined,
      useSdk: args.useSdk,
    });
    console.log(JSON.stringify(res, null, 2));
    return;
  }

  if (args.verifyT136) {
    const res = await verifyT136({
      baseUrl: args.baseUrl,
      username: args.username,
      password: args.password,
      clientId: args.clientId || undefined,
      linkedAgentUid: args.linkedAgentUid || undefined,
      redirectUri: args.redirectUri,
      scope: args.scope,
      useSdk: args.useSdk,
    });
    console.log(JSON.stringify(res, null, 2));
    return;
  }

  if (args.verifyT135) {
    const res = await verifyT135({
      baseUrl: args.baseUrl,
      token: args.token,
      restToken: args.restToken || undefined,
      modelKey: args.modelKey || undefined,
      revokedToken: args.revokedToken || undefined,
      expiredToken: args.expiredToken || undefined,
      hiddenTool: args.hiddenTool || undefined,
      useSdk: args.useSdk,
    });
    console.log(JSON.stringify(res, null, 2));
    return;
  }

  const client = new NookrelMcpClient({
    baseUrl: args.baseUrl,
    token: args.token,
    locale: args.locale,
  });
  await client.initialize("2025-11-25");
  await client.sendInitialized();
  const out = args.tool
    ? await client.callTool(args.tool, JSON.parse(args.toolArgs || "{}"))
    : await client.listTools();
  await client.disconnect();
  console.log(JSON.stringify({ status: out.status, ok: out.ok, body: out.json }, null, 2));
  if (!out.ok) process.exitCode = 1;
}

const isEntrypoint =
  process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isEntrypoint) {
  main().catch((err) => {
    console.error(JSON.stringify({ ok: false, error: err instanceof Error ? err.message : String(err) }));
    process.exit(1);
  });
}

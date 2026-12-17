#!/usr/bin/env node
/**
 * Nookrel EC-17 Standalone Remote MCP Streamable HTTP Client (T135–T143).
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
import http from "node:http";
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

function extractMcpErrorCode(parsed) {
  const p = parsed?.payload;
  if (!p || typeof p !== "object") return "";
  if (typeof p.code === "string" && p.code) return p.code;
  if (typeof p.error?.code === "string" && p.error.code) return p.error.code;
  if (typeof p.data?.code === "string" && p.data.code) return p.data.code;
  return "";
}

function mcpErrorMatchesCode(parsed, expectedCode) {
  if (!parsed?.isError) return false;
  const code = extractMcpErrorCode(parsed);
  if (code === expectedCode) return true;
  const serialized = JSON.stringify(parsed.payload || {});
  return serialized.includes(expectedCode);
}

/**
 * Verifies that a serialized summary object contains ZERO raw secrets or token patterns.
 * Throws if any raw secret leaked.
 *
 * @param {unknown} obj
 * @param {Iterable<string>} rawSecrets
 * @returns {{ clean: boolean; leaked_count: number; raw_token_pattern_hits: number }}
 */
export function assertOutputSecretsRedacted(obj, rawSecrets = []) {
  const serialized = typeof obj === "string" ? obj : JSON.stringify(obj);
  let leakedCount = 0;
  for (const s of rawSecrets) {
    if (typeof s === "string" && s.length >= 6 && serialized.includes(s)) {
      leakedCount += 1;
    }
  }
  const rawPatterns = [
    /\bnka_(?:rest|mcp)_[A-Za-z0-9_-]{16,}\b/,
    /\bnko_(?:at|rt|code)_[A-Za-z0-9_-]{16,}\b/,
    /\bnkl_[A-Za-z0-9_-]{16,}\b/,
    /\bwhsec_[A-Za-z0-9_-]{16,}\b/,
  ];
  let patternHits = 0;
  for (const re of rawPatterns) {
    if (re.test(serialized)) patternHits += 1;
  }
  const clean = leakedCount === 0 && patternHits === 0;
  if (!clean) {
    throw new Error(
      `Secret redaction violation: leaked_count=${leakedCount} raw_token_pattern_hits=${patternHits}`,
    );
  }
  return { clean: true, leaked_count: 0, raw_token_pattern_hits: 0 };
}

async function withOfficialSdkClient(mcpUrl, token, fn) {
  const { Client } = await import("@modelcontextprotocol/sdk/client/index.js");
  const { StreamableHTTPClientTransport } = await import(
    "@modelcontextprotocol/sdk/client/streamableHttp.js"
  );
  const endpoint = new URL(
    mcpUrl.endsWith("/mcp") ? mcpUrl : `${mcpUrl.replace(/\/+$/, "")}/mcp`,
  );
  const client = new Client({ name: "nk-official-sdk-t139-verifier", version: "1.0.0" });
  const transport = new StreamableHTTPClientTransport(endpoint, {
    requestInit: {
      headers: {
        Authorization: `Bearer ${token}`,
        "X-Nookrel-Locale": "en",
      },
    },
  });
  await client.connect(transport);
  try {
    return await fn(client);
  } finally {
    try {
      await client.close();
    } catch {
      // ignore close errors on already-terminated transports
    }
  }
}

/**
 * Optional official `@modelcontextprotocol/sdk` T139 live MCP roundtrip helper.
 */
export async function verifyWithOfficialSdkT139(cfg) {
  return withOfficialSdkClient(cfg.mcpUrl || cfg.baseUrl, cfg.mcpToken, async (client) => {
    const listed = await client.listTools();
    const names = (listed?.tools || []).map((t) => t.name);
    const prjCall = parseMcpToolResult(
      await client.callTool({ name: "nookrel.projects.list", arguments: { limit: 20 } }),
    );
    const projItems = prjCall.payload?.data?.items || [];
    return {
      sdk_t139_verified:
        !prjCall.isError &&
        names.includes("nookrel.projects.list") &&
        (!cfg.projectUid || projItems.some((p) => p.project_uid === cfg.projectUid)),
      tools_count: names.length,
      has_member_request_change: names.includes("nookrel.projects.members.request_change"),
      has_member_list_changes: names.includes("nookrel.projects.members.list_changes"),
      projects_count: projItems.length,
    };
  });
}

function resolveGuideUrl(guideUrl, fallbackOrigin, expectedSuffix) {
  const raw = String(guideUrl || "").trim();
  if (!raw) return `${fallbackOrigin}${expectedSuffix}`;
  try {
    const parsed = new URL(raw);
    if (parsed.origin === fallbackOrigin) {
      return raw.replace(/\/+$/, "");
    }
    return `${fallbackOrigin}${parsed.pathname}`.replace(/\/+$/, "");
  } catch {
    return `${fallbackOrigin}${expectedSuffix}`;
  }
}

/**
 * Runs the full T139 live Agent Management Center, API Overview, Single-Channel Revocation,
 * Lost-Key Reissue, Planned Rotation, Allowlisted Project Member Maintenance + Human Confirmation,
 * and Emergency Revocation verification suite against a live single-port Nookrel server.
 *
 * Compatible with `--use-sdk` (official `@modelcontextprotocol/sdk` Client + StreamableHTTPClientTransport).
 * Strictly redacts all secrets from returned JSON (zero raw tokens printed).
 */
export async function verifyT139(cfg) {
  const baseUrl = String(cfg.baseUrl || "http://127.0.0.1:18080").replace(/\/+$/, "");
  const origin = new URL(baseUrl).origin;
  const tag = crypto.randomUUID().slice(0, 6);
  const checks = [];
  const allRawSecrets = new Set();

  const initToken = cfg.initToken || process.env.NK_INIT_TOKEN || process.env.NOOKREL_INIT_TOKEN || "";
  const adminUsername = cfg.username || "root_admin";
  const adminPassword = cfg.password || `T139Admin!${crypto.randomBytes(6).toString("hex")}`;
  const memberPassword = `T139Member!${crypto.randomBytes(6).toString("hex")}`;
  if (initToken) allRawSecrets.add(initToken);
  allRawSecrets.add(adminPassword);
  allRawSecrets.add(memberPassword);

  // 1. Check initialization status; bootstrap if uninitialized, then log in as root_admin
  const status0 = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/status`);
  assertCheck(
    checks,
    "t139_auth_status_200",
    status0.status === 200 && typeof status0.json?.initialized === "boolean",
    `status=${status0.status} initialized=${status0.json?.initialized}`,
  );

  if (status0.json?.initialized === false) {
    if (!initToken) {
      throw new Error(
        "Server is uninitialized; provide --init-token (or NK_INIT_TOKEN / NOOKREL_INIT_TOKEN) to bootstrap",
      );
    }
    const setupRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/setup`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: origin },
      body: JSON.stringify({
        init_token: initToken,
        team_name: `Nookrel T139 Team ${tag}`,
        admin_username: adminUsername,
        admin_password: adminPassword,
        visitor_locale: "en",
      }),
    });
    if (setupRes.json?.recovery_credential_once) {
      allRawSecrets.add(String(setupRes.json.recovery_credential_once));
    }
    assertCheck(
      checks,
      "t139_bootstrap_setup_201",
      setupRes.status === 201 && Boolean(setupRes.json?.admin_user_uid),
      `status=${setupRes.status} admin_uid=${setupRes.json?.admin_user_uid || ""}`,
    );
  }

  async function humanLogin(identifier, password) {
    const loginRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/login`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: origin },
      body: JSON.stringify({ identifier, password, visitor_locale: "en" }),
    });
    const cookie = extractCookieHeader(loginRes.setCookies);
    let csrf = loginRes.json?.csrf_token || "";
    let userUid = loginRes.json?.user?.user_uid || "";
    if (cookie && (!csrf || !userUid)) {
      const st = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/status`, {
        headers: { Cookie: cookie },
      });
      csrf = csrf || st.json?.csrf_token || "";
      userUid = userUid || st.json?.user?.user_uid || "";
    }
    return {
      status: loginRes.status,
      cookie,
      csrf,
      userUid,
      readHeaders: { Cookie: cookie, "X-Nookrel-Locale": "en" },
      writeHeaders: {
        "Content-Type": "application/json",
        Origin: origin,
        Cookie: cookie,
        "X-CSRF-Token": csrf,
        "X-Nookrel-Locale": "en",
      },
    };
  }

  const rootSess = await humanLogin(adminUsername, adminPassword);
  assertCheck(
    checks,
    "t139_root_admin_login_200",
    rootSess.status === 200 && Boolean(rootSess.cookie && rootSess.csrf && rootSess.userUid),
    `status=${rootSess.status} user_uid=${rootSess.userUid}`,
  );

  // 2. Create two ordinary human members (alice_allow, bob_denied), project_admin (padmin), and a project
  const aliceUsername = `alice_allow_${tag}`;
  const bobUsername = `bob_denied_${tag}`;
  const padminUsername = `padmin_${tag}`;

  const createAlice = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/admin/users`, {
    method: "POST",
    headers: rootSess.writeHeaders,
    body: JSON.stringify({
      username: aliceUsername,
      password: memberPassword,
      team_role: "member",
      locale: "en",
    }),
  });
  const aliceUid = createAlice.json?.user_uid || "";
  assertCheck(
    checks,
    "t139_create_alice_allow_201",
    createAlice.status === 201 && Boolean(aliceUid),
    `status=${createAlice.status} uid=${aliceUid}`,
  );

  const createBob = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/admin/users`, {
    method: "POST",
    headers: rootSess.writeHeaders,
    body: JSON.stringify({
      username: bobUsername,
      password: memberPassword,
      team_role: "member",
      locale: "en",
    }),
  });
  const bobUid = createBob.json?.user_uid || "";
  assertCheck(
    checks,
    "t139_create_bob_denied_201",
    createBob.status === 201 && Boolean(bobUid),
    `status=${createBob.status} uid=${bobUid}`,
  );

  const createPadmin = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/admin/users`, {
    method: "POST",
    headers: rootSess.writeHeaders,
    body: JSON.stringify({
      username: padminUsername,
      password: memberPassword,
      team_role: "member",
      locale: "en",
    }),
  });
  const padminUid = createPadmin.json?.user_uid || "";
  assertCheck(
    checks,
    "t139_create_padmin_201",
    createPadmin.status === 201 && Boolean(padminUid),
    `status=${createPadmin.status} uid=${padminUid}`,
  );

  const createProj = await fetchJsonWithMeta(`${baseUrl}/api/v1/projects`, {
    method: "POST",
    headers: rootSess.writeHeaders,
    body: JSON.stringify({
      name: `T139 Agent Mgmt ${tag}`,
      description: "T139 live REST & MCP verification project",
    }),
  });
  const projectUid = createProj.json?.project?.project_uid || createProj.json?.project_uid || "";
  assertCheck(
    checks,
    "t139_create_project_201",
    (createProj.status === 201 || createProj.status === 200) && Boolean(projectUid),
    `status=${createProj.status} project_uid=${projectUid}`,
  );

  const addPadmin = await fetchJsonWithMeta(`${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/members`, {
    method: "POST",
    headers: rootSess.writeHeaders,
    body: JSON.stringify({
      subject_uid: padminUid,
      subject_kind: "human",
      role: "project_admin",
      granted_actions: "read,write,manage",
    }),
  });
  assertCheck(
    checks,
    "t139_assign_padmin_project_admin_200",
    addPadmin.status === 200 || addPadmin.status === 201,
    `status=${addPadmin.status}`,
  );

  const padminSess = await humanLogin(padminUsername, memberPassword);
  assertCheck(
    checks,
    "t139_padmin_login_200",
    padminSess.status === 200 && Boolean(padminSess.cookie && padminSess.csrf),
    `status=${padminSess.status} user_uid=${padminSess.userUid}`,
  );

  // 3. Create Agent via Wizard (avatar, responsibility, owner, default 90-day TTL, tasks+member_manage, REST+MCP)
  const wizardRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/agents/wizard`, {
    method: "POST",
    headers: rootSess.writeHeaders,
    body: JSON.stringify({
      display_name: `T139 Live Bot ${tag}`,
      responsibility: "External REST & MCP verification with allowlisted member maintenance",
      owner_user_uid: rootSess.userUid,
      avatar_color: "#0ea5e9",
      avatar_initials: "TB",
      locale: "en",
      project_grants: [
        {
          project_uid: projectUid,
          role: "editor",
          granted_actions: ["tasks", "member_manage"],
          allow_export: false,
          allow_delete_own: false,
        },
      ],
      web_login_enabled: false,
      rest_enabled: true,
      mcp_enabled: true,
      approval_policy: "preview",
      quota_rpm: 120,
      quota_daily_calls: 10000,
      can_create_project: false,
    }),
  });
  const agentObj = wizardRes.json?.agent;
  const agentUid = agentObj?.agent_uid || "";
  const connectionGuide = wizardRes.json?.connection_guide || agentObj?.connection_guide || {};
  const issuedOnce = Array.isArray(wizardRes.json?.issued_tokens_once) ? wizardRes.json.issued_tokens_once : [];
  const restIssued1 = issuedOnce.find((t) => t.channel === "rest");
  const mcpIssued1 = issuedOnce.find((t) => t.channel === "mcp");
  const restSecret1 = restIssued1?.raw_token_once || "";
  const mcpSecret1 = mcpIssued1?.raw_token_once || "";
  const restTokenUid1 = restIssued1?.token_uid || "";
  const mcpTokenUid1 = mcpIssued1?.token_uid || "";
  if (restSecret1) allRawSecrets.add(restSecret1);
  if (mcpSecret1) allRawSecrets.add(mcpSecret1);

  assertCheck(
    checks,
    "t139_agent_wizard_create_default_90d_and_onetime_keys",
    (wizardRes.status === 201 || wizardRes.status === 200) &&
      Boolean(agentUid) &&
      agentObj?.avatar_color === "#0ea5e9" &&
      agentObj?.avatar_initials === "TB" &&
      agentObj?.owner_user_uid === rootSess.userUid &&
      agentObj?.default_ttl_days === 90 &&
      restIssued1?.ttl_days === 90 &&
      mcpIssued1?.ttl_days === 90 &&
      restSecret1.startsWith("nka_rest_") &&
      mcpSecret1.startsWith("nka_mcp_") &&
      String(connectionGuide.rest_base_url || "").endsWith("/api/v1/ext") &&
      String(connectionGuide.mcp_url || "").endsWith("/mcp"),
    `status=${wizardRes.status} agent=${agentUid} ttl=${agentObj?.default_ttl_days} rest=${redactSecret(restSecret1)} mcp=${redactSecret(mcpSecret1)}`,
  );

  // 4. Verify shortened 7-day token issuance (then revoke it cleanly so restTokenUid1 stays sole active REST key)
  const shortTokRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/agents/${encodeURIComponent(agentUid)}/tokens`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({
        channel: "rest",
        label: "t139-short-7d",
        ttl_days: 7,
      }),
    },
  );
  const shortTokUid = shortTokRes.json?.token_uid || "";
  const shortSecret = shortTokRes.json?.raw_token_once || "";
  if (shortSecret) allRawSecrets.add(shortSecret);
  assertCheck(
    checks,
    "t139_shortened_7d_token_issued",
    (shortTokRes.status === 201 || shortTokRes.status === 200) &&
      Boolean(shortTokUid) &&
      shortSecret.startsWith("nka_rest_") &&
      shortTokRes.json?.ttl_days === 7 &&
      Number(shortTokRes.json?.expires_at_ms) < Number(restIssued1?.expires_at_ms),
    `status=${shortTokRes.status} ttl_days=${shortTokRes.json?.ttl_days} tok=${redactSecret(shortSecret)}`,
  );
  // Revoke temporary 7-day token immediately so subsequent single-channel checks isolate restTokenUid1 cleanly
  const revShortRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/agents/${encodeURIComponent(agentUid)}/tokens/${encodeURIComponent(shortTokUid)}/revoke`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({ reason: "t139_cleanup_short_7d" }),
    },
  );
  assertCheck(
    checks,
    "t139_shortened_7d_token_revoked_cleanup",
    revShortRes.status === 200 && revShortRes.json?.status === "revoked",
    `status=${revShortRes.status}`,
  );

  // 5. Re-read Agent Detail & API Overview -> assert NEITHER leaks raw REST or MCP secret (prefix & fingerprint only!)
  const detailRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/agents/${encodeURIComponent(agentUid)}/detail`,
    { headers: rootSess.readHeaders },
  );
  const overviewRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/api-management/overview`, {
    headers: rootSess.readHeaders,
  });
  const detailLeaks =
    detailRes.text.includes(restSecret1) ||
    detailRes.text.includes(mcpSecret1) ||
    detailRes.text.includes(shortSecret) ||
    detailRes.text.includes("raw_token_once");
  const overviewLeaks =
    overviewRes.text.includes(restSecret1) ||
    overviewRes.text.includes(mcpSecret1) ||
    overviewRes.text.includes(shortSecret) ||
    overviewRes.text.includes("raw_token_once");
  const detailTokens = detailRes.json?.tokens || [];
  const overviewTokens = overviewRes.json?.tokens || [];
  const detailHasMeta =
    detailTokens.some(
      (t) =>
        t.token_uid === restTokenUid1 &&
        String(t.token_prefix || "").includes("...") &&
        String(t.fingerprint || "").startsWith("sha256:"),
    ) &&
    detailTokens.some(
      (t) =>
        t.token_uid === mcpTokenUid1 &&
        String(t.token_prefix || "").includes("...") &&
        String(t.fingerprint || "").startsWith("sha256:"),
    );
  const overviewHasMeta =
    overviewTokens.some(
      (t) =>
        t.token_uid === restTokenUid1 &&
        String(t.token_prefix || "").includes("...") &&
        String(t.fingerprint || "").startsWith("sha256:"),
    ) &&
    overviewTokens.some(
      (t) =>
        t.token_uid === mcpTokenUid1 &&
        String(t.token_prefix || "").includes("...") &&
        String(t.fingerprint || "").startsWith("sha256:"),
    );
  assertCheck(
    checks,
    "t139_reread_detail_and_overview_zero_raw_secrets",
    detailRes.status === 200 &&
      overviewRes.status === 200 &&
      !detailLeaks &&
      !overviewLeaks &&
      detailHasMeta &&
      overviewHasMeta,
    `detail_status=${detailRes.status} overview_status=${overviewRes.status} leaks=${detailLeaks || overviewLeaks}`,
  );

  // 6. Connect BOTH REST (connection_guide.rest_base_url + "/meta") AND MCP (connection_guide.mcp_url) with one-time keys
  const liveRestBaseUrl = resolveGuideUrl(connectionGuide.rest_base_url, origin, "/api/v1/ext");
  const liveMcpUrl = resolveGuideUrl(connectionGuide.mcp_url, origin, "/mcp");

  async function callRestMeta(token) {
    return fetchJsonWithMeta(`${liveRestBaseUrl}/meta`, {
      method: "GET",
      headers: {
        Authorization: `Bearer ${token}`,
        "X-Nookrel-Locale": "en",
      },
    });
  }

  async function runMcpSmoke(token) {
    if (cfg.useSdk) {
      return withOfficialSdkClient(liveMcpUrl, token, async (client) => {
        const listed = await client.listTools();
        const names = (listed?.tools || []).map((t) => t.name);
        const prj = parseMcpToolResult(
          await client.callTool({ name: "nookrel.projects.list", arguments: { limit: 20 } }),
        );
        const items = prj.payload?.data?.items || [];
        return {
          ok: !prj.isError && names.includes("nookrel.projects.list") && items.some((p) => p.project_uid === projectUid),
          transport: "official-sdk",
          toolsCount: names.length,
          hasMemberTool: names.includes("nookrel.projects.members.request_change"),
          projectsCount: items.length,
        };
      });
    }
    const mcp = new NookrelMcpClient({ baseUrl: liveMcpUrl, token, locale: "en" });
    const init = await mcp.initialize("2025-11-25");
    if (init.status !== 200 || !mcp.sessionId) {
      return { ok: false, transport: "native", status: init.status };
    }
    await mcp.sendInitialized();
    const listed = await mcp.listTools();
    const names = (listed.json?.result?.tools || []).map((t) => t.name);
    const prj = parseMcpToolResult(await mcp.callTool("nookrel.projects.list", { limit: 20 }));
    const items = prj.payload?.data?.items || [];
    await mcp.disconnect();
    return {
      ok:
        listed.status === 200 &&
        !prj.isError &&
        names.includes("nookrel.projects.list") &&
        items.some((p) => p.project_uid === projectUid),
      transport: "native",
      toolsCount: names.length,
      hasMemberTool: names.includes("nookrel.projects.members.request_change"),
      projectsCount: items.length,
    };
  }

  const restMeta1 = await callRestMeta(restSecret1);
  assertCheck(
    checks,
    "t139_rest_connect_with_onetime_key_200",
    restMeta1.status === 200,
    `status=${restMeta1.status}`,
  );

  const mcpSmoke1 = await runMcpSmoke(mcpSecret1);
  assertCheck(
    checks,
    "t139_mcp_connect_with_onetime_key_200",
    mcpSmoke1.ok && mcpSmoke1.hasMemberTool,
    `transport=${mcpSmoke1.transport} tools=${mcpSmoke1.toolsCount} has_member_tool=${mcpSmoke1.hasMemberTool}`,
  );

  // 7. Run POST /api/v1/agents/{agent_uid}/test-connection -> assert overall_ok === true
  const testConnRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/agents/${encodeURIComponent(agentUid)}/test-connection`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({}),
    },
  );
  assertCheck(
    checks,
    "t139_test_connection_overall_ok",
    testConnRes.status === 200 && testConnRes.json?.overall_ok === true,
    `status=${testConnRes.status} overall_ok=${testConnRes.json?.overall_ok} checks=${(testConnRes.json?.checks || []).length}`,
  );

  // 8. Single-channel revocation: revoke REST token -> old REST gets 401, while MCP STILL succeeds!
  const revokeRestRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/agents/${encodeURIComponent(agentUid)}/tokens/${encodeURIComponent(restTokenUid1)}/revoke`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({ reason: "t139_single_channel_revoke_rest_only" }),
    },
  );
  assertCheck(
    checks,
    "t139_single_channel_revoke_rest_200",
    revokeRestRes.status === 200 && revokeRestRes.json?.status === "revoked",
    `status=${revokeRestRes.status} token_status=${revokeRestRes.json?.status}`,
  );

  const restAfterRevoke = await callRestMeta(restSecret1);
  assertCheck(
    checks,
    "t139_single_channel_revoked_rest_gets_401",
    restAfterRevoke.status === 401,
    `status=${restAfterRevoke.status} code=${restAfterRevoke.json?.code}`,
  );

  const mcpAfterRestRevoke = await runMcpSmoke(mcpSecret1);
  assertCheck(
    checks,
    "t139_single_channel_revoke_mcp_still_succeeds",
    mcpAfterRestRevoke.ok,
    `transport=${mcpAfterRestRevoke.transport} tools=${mcpAfterRestRevoke.toolsCount} projects=${mcpAfterRestRevoke.projectsCount}`,
  );

  // 9. Lost-key reissue: POST /api/v1/agents/{agent_uid}/tokens/{rest_token_uid}/reissue -> new REST works, old stays 401
  const reissueRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/agents/${encodeURIComponent(agentUid)}/tokens/${encodeURIComponent(restTokenUid1)}/reissue`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({ ttl_days: 30 }),
    },
  );
  const restTokenUid2 = reissueRes.json?.token_uid || "";
  const restSecret2 = reissueRes.json?.raw_token_once || "";
  if (restSecret2) allRawSecrets.add(restSecret2);
  assertCheck(
    checks,
    "t139_lost_key_reissue_rest_201",
    (reissueRes.status === 201 || reissueRes.status === 200) &&
      Boolean(restTokenUid2) &&
      restSecret2.startsWith("nka_rest_") &&
      restSecret2 !== restSecret1,
    `status=${reissueRes.status} new_rest=${redactSecret(restSecret2)}`,
  );

  const restMeta2 = await callRestMeta(restSecret2);
  const restMetaOldStill = await callRestMeta(restSecret1);
  assertCheck(
    checks,
    "t139_lost_key_reissue_new_works_old_401",
    restMeta2.status === 200 && restMetaOldStill.status === 401,
    `new_status=${restMeta2.status} old_status=${restMetaOldStill.status}`,
  );

  // 10. Planned rotation: POST /api/v1/agents/{agent_uid}/tokens/{mcp_token_uid}/rotate -> new MCP works, old gets 401
  const rotateRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/agents/${encodeURIComponent(agentUid)}/tokens/${encodeURIComponent(mcpTokenUid1)}/rotate`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({
        ttl_days: 60,
        label: "t139-planned-rot-mcp",
        revoke_old_immediately: true,
      }),
    },
  );
  const mcpTokenUid2 = rotateRes.json?.token_uid || "";
  const mcpSecret2 = rotateRes.json?.raw_token_once || "";
  if (mcpSecret2) allRawSecrets.add(mcpSecret2);
  assertCheck(
    checks,
    "t139_planned_rotation_mcp_201",
    (rotateRes.status === 201 || rotateRes.status === 200) &&
      Boolean(mcpTokenUid2) &&
      mcpSecret2.startsWith("nka_mcp_") &&
      mcpSecret2 !== mcpSecret1,
    `status=${rotateRes.status} new_mcp=${redactSecret(mcpSecret2)}`,
  );

  const mcpSmoke2 = await runMcpSmoke(mcpSecret2);
  assertCheck(
    checks,
    "t139_planned_rotation_new_mcp_works",
    mcpSmoke2.ok,
    `transport=${mcpSmoke2.transport} tools=${mcpSmoke2.toolsCount}`,
  );

  const oldMcpProbe = new NookrelMcpClient({ baseUrl: liveMcpUrl, token: mcpSecret1, locale: "en" });
  const oldMcpRes = await oldMcpProbe.postRpc(
    { jsonrpc: "2.0", id: 9101, method: "tools/list", params: {} },
    { sessionId: null, preserveSession: true },
  );
  assertCheck(
    checks,
    "t139_planned_rotation_old_mcp_401",
    oldMcpRes.status === 401,
    `status=${oldMcpRes.status} code=${oldMcpRes.json?.code}`,
  );

  // 11. Configure project member allowlist policy allowing ONLY alice_allow with roles ["editor","viewer"]
  const policyRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/agent-member-policies`,
    {
      method: "POST",
      headers: padminSess.writeHeaders,
      body: JSON.stringify({
        agent_uid: agentUid,
        enabled: true,
        allowed_user_uids: [aliceUid],
        allowed_roles: ["editor", "viewer"],
        max_members_per_run: 5,
        max_total_managed: 10,
      }),
    },
  );
  assertCheck(
    checks,
    "t139_configure_member_allowlist_policy_200",
    (policyRes.status === 200 || policyRes.status === 201) &&
      policyRes.json?.enabled === true &&
      Array.isArray(policyRes.json?.allowed_user_uids) &&
      policyRes.json.allowed_user_uids.includes(aliceUid) &&
      !policyRes.json.allowed_user_uids.includes(bobUid),
    `status=${policyRes.status} allowed=${(policyRes.json?.allowed_user_uids || []).join(",")}`,
  );

  // 12. Member-change guardrails + allowlisted human-confirmed workflow via BOTH REST & MCP
  async function restMemberChange(payload) {
    return fetchJsonWithMeta(
      `${liveRestBaseUrl}/projects/${encodeURIComponent(projectUid)}/member-changes`,
      {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${restSecret2}`,
          "X-Nookrel-Locale": "en",
        },
        body: JSON.stringify(payload),
      },
    );
  }

  async function runMcpMemberCalls(fn) {
    if (cfg.useSdk) {
      return withOfficialSdkClient(liveMcpUrl, mcpSecret2, async (client) => {
        const call = async (name, args) =>
          parseMcpToolResult(await client.callTool({ name, arguments: args }));
        return fn(call);
      });
    }
    const mcp = new NookrelMcpClient({ baseUrl: liveMcpUrl, token: mcpSecret2, locale: "en" });
    await mcp.initialize("2025-11-25");
    await mcp.sendInitialized();
    try {
      const call = async (name, args) => parseMcpToolResult(await mcp.callTool(name, args));
      return await fn(call);
    } finally {
      await mcp.disconnect();
    }
  }

  // 12a. Off-list target (bob_denied) -> REJECTED 403 / MEMBER_NOT_IN_ALLOWLIST
  const restOfflist = await restMemberChange({
    action: "add_member",
    target_user_uid: bobUid,
    target_role: "viewer",
    reason: "t139 offlist check rest",
  });
  assertCheck(
    checks,
    "t139_rest_offlist_target_rejected_403",
    restOfflist.status === 403 && restOfflist.json?.code === "MEMBER_NOT_IN_ALLOWLIST",
    `status=${restOfflist.status} code=${restOfflist.json?.code}`,
  );

  // 12b. Role escalation (alice_allow as project_admin) -> REJECTED 403 / AGENT_ROLE_CEILING_EXCEEDED
  const restRoleEsc = await restMemberChange({
    action: "add_member",
    target_user_uid: aliceUid,
    target_role: "project_admin",
    reason: "t139 role ceiling rest",
  });
  assertCheck(
    checks,
    "t139_rest_role_escalation_rejected_403",
    restRoleEsc.status === 403 && restRoleEsc.json?.code === "AGENT_ROLE_CEILING_EXCEEDED",
    `status=${restRoleEsc.status} code=${restRoleEsc.json?.code}`,
  );

  // 12c. Self-modify (target_user_uid = agent_uid) -> REJECTED 403 / AGENT_SELF_OR_AGENT_AUTH_FORBIDDEN
  const restSelfMod = await restMemberChange({
    action: "add_member",
    target_user_uid: agentUid,
    target_role: "editor",
    reason: "t139 self modify rest",
  });
  assertCheck(
    checks,
    "t139_rest_self_modify_rejected_403",
    restSelfMod.status === 403 && restSelfMod.json?.code === "AGENT_SELF_OR_AGENT_AUTH_FORBIDDEN",
    `status=${restSelfMod.status} code=${restSelfMod.json?.code}`,
  );

  // 12d. Allowlisted ordinary member (alice_allow as editor via REST) -> ACCEPTED as pending_confirmation (ZERO direct mutation!)
  const restAddAlice = await restMemberChange({
    action: "add_member",
    target_user_uid: aliceUid,
    target_role: "editor",
    reason: "t139 allowlisted add via rest",
  });
  const restAddObj = restAddAlice.json?.request ?? restAddAlice.json;
  const addReqUid = restAddObj?.request_uid || "";
  assertCheck(
    checks,
    "t139_rest_allowlisted_add_pending_confirmation",
    (restAddAlice.status === 201 || restAddAlice.status === 200) &&
      Boolean(addReqUid) &&
      restAddObj?.status === "pending_confirmation",
    `status=${restAddAlice.status} req=${addReqUid} req_status=${restAddObj?.status}`,
  );

  const membersBeforeConfirm = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/members`,
    { headers: padminSess.readHeaders },
  );
  const alicePresentBefore = (membersBeforeConfirm.json?.members || []).some(
    (m) => m.subject_uid === aliceUid,
  );
  assertCheck(
    checks,
    "t139_zero_direct_mutation_before_human_confirm",
    membersBeforeConfirm.status === 200 && !alicePresentBefore,
    `alice_present_before_confirm=${alicePresentBefore}`,
  );

  // Human project_admin approves via POST /api/v1/projects/agent-member-changes/{request_uid}/decide
  const decideAddRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/agent-member-changes/${encodeURIComponent(addReqUid)}/decide`,
    {
      method: "POST",
      headers: padminSess.writeHeaders,
      body: JSON.stringify({
        approve: true,
        note: "T139 human project_admin approval",
      }),
    },
  );
  assertCheck(
    checks,
    "t139_human_admin_approves_add_request",
    decideAddRes.status === 200 &&
      decideAddRes.json?.status === "approved" &&
      decideAddRes.json?.decided_by_uid === padminUid,
    `status=${decideAddRes.status} req_status=${decideAddRes.json?.status}`,
  );

  const membersAfterConfirm = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/members`,
    { headers: padminSess.readHeaders },
  );
  const aliceMemberRec = (membersAfterConfirm.json?.members || []).find(
    (m) => m.subject_uid === aliceUid,
  );
  assertCheck(
    checks,
    "t139_membership_applied_after_human_confirm",
    membersAfterConfirm.status === 200 && aliceMemberRec?.role === "editor",
    `role=${aliceMemberRec?.role || "missing"}`,
  );

  const activityAfterAdd = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/activity`,
    { headers: padminSess.readHeaders },
  );
  const actListAdd = activityAfterAdd.json?.activities ?? activityAfterAdd.json?.items ?? [];
  const hasAddActivity = actListAdd.some(
    (a) =>
      a.action === "project.member_added_by_agent" &&
      (a.resource_uid === aliceUid || String(a.summary || "").includes(addReqUid)),
  );
  assertCheck(
    checks,
    "t139_membership_add_traceable_in_project_activity",
    activityAfterAdd.status === 200 && hasAddActivity,
    `activities=${actListAdd.length} found=${hasAddActivity}`,
  );

  // 12e. MCP member-change checks (off-list, role ceiling, self-modify, allowlisted remove_member, list_changes)
  let removeReqUid = "";
  let mcpListUids = [];
  await runMcpMemberCalls(async (callMcp) => {
    const mcpOfflist = await callMcp("nookrel.projects.members.request_change", {
      project_uid: projectUid,
      action: "add_member",
      target_user_uid: bobUid,
      target_role: "viewer",
      reason: "t139 offlist check mcp",
    });
    assertCheck(
      checks,
      "t139_mcp_offlist_target_rejected",
      mcpErrorMatchesCode(mcpOfflist, "MEMBER_NOT_IN_ALLOWLIST"),
      `isError=${mcpOfflist.isError} code=${extractMcpErrorCode(mcpOfflist)}`,
    );

    const mcpRoleEsc = await callMcp("nookrel.projects.members.request_change", {
      project_uid: projectUid,
      action: "add_member",
      target_user_uid: aliceUid,
      target_role: "root_admin",
      reason: "t139 role ceiling mcp",
    });
    assertCheck(
      checks,
      "t139_mcp_role_escalation_rejected",
      mcpErrorMatchesCode(mcpRoleEsc, "AGENT_ROLE_CEILING_EXCEEDED"),
      `isError=${mcpRoleEsc.isError} code=${extractMcpErrorCode(mcpRoleEsc)}`,
    );

    const mcpSelfMod = await callMcp("nookrel.projects.members.request_change", {
      project_uid: projectUid,
      action: "remove_member",
      target_user_uid: agentUid,
      reason: "t139 self modify mcp",
    });
    assertCheck(
      checks,
      "t139_mcp_self_modify_rejected",
      mcpErrorMatchesCode(mcpSelfMod, "AGENT_SELF_OR_AGENT_AUTH_FORBIDDEN"),
      `isError=${mcpSelfMod.isError} code=${extractMcpErrorCode(mcpSelfMod)}`,
    );

    const mcpRemoveAlice = await callMcp("nookrel.projects.members.request_change", {
      project_uid: projectUid,
      action: "remove_member",
      target_user_uid: aliceUid,
      reason: "t139 allowlisted remove via mcp",
    });
    const mcpRemoveObj =
      mcpRemoveAlice.payload?.data?.request ?? mcpRemoveAlice.payload?.data ?? mcpRemoveAlice.payload;
    removeReqUid = mcpRemoveObj?.request_uid || "";
    assertCheck(
      checks,
      "t139_mcp_allowlisted_remove_pending_confirmation",
      !mcpRemoveAlice.isError &&
        Boolean(removeReqUid) &&
        mcpRemoveObj?.status === "pending_confirmation",
      `isError=${mcpRemoveAlice.isError} req=${removeReqUid} status=${mcpRemoveObj?.status}`,
    );

    const mcpListRes = await callMcp("nookrel.projects.members.list_changes", {
      project_uid: projectUid,
    });
    const rawMcpItems =
      mcpListRes.payload?.data?.items ??
      mcpListRes.payload?.data?.requests ??
      (Array.isArray(mcpListRes.payload?.data) ? mcpListRes.payload.data : []);
    mcpListUids = rawMcpItems.map((r) => r.request_uid).filter(Boolean);
    assertCheck(
      checks,
      "t139_mcp_list_member_changes_ok",
      !mcpListRes.isError && mcpListUids.includes(addReqUid) && mcpListUids.includes(removeReqUid),
      `count=${mcpListUids.length}`,
    );
  });

  // Verify REST list member-changes parity & zero direct removal before human confirm
  const restListChanges = await fetchJsonWithMeta(
    `${liveRestBaseUrl}/projects/${encodeURIComponent(projectUid)}/member-changes`,
    {
      method: "GET",
      headers: {
        Authorization: `Bearer ${restSecret2}`,
        "X-Nookrel-Locale": "en",
      },
    },
  );
  const restListItems = restListChanges.json?.items ?? restListChanges.json?.requests ?? [];
  const restListUids = restListItems.map((r) => r.request_uid).filter(Boolean);
  assertCheck(
    checks,
    "t139_rest_mcp_member_changes_list_parity",
    restListChanges.status === 200 &&
      restListUids.includes(addReqUid) &&
      restListUids.includes(removeReqUid),
    `rest_count=${restListUids.length} mcp_count=${mcpListUids.length}`,
  );

  const membersBeforeRemoveConfirm = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/members`,
    { headers: padminSess.readHeaders },
  );
  const aliceStillPresent = (membersBeforeRemoveConfirm.json?.members || []).some(
    (m) => m.subject_uid === aliceUid,
  );
  assertCheck(
    checks,
    "t139_mcp_remove_zero_direct_mutation_before_confirm",
    membersBeforeRemoveConfirm.status === 200 && aliceStillPresent,
    `alice_still_present=${aliceStillPresent}`,
  );

  const decideRemoveRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/agent-member-changes/${encodeURIComponent(removeReqUid)}/decide`,
    {
      method: "POST",
      headers: padminSess.writeHeaders,
      body: JSON.stringify({
        approve: true,
        note: "T139 human project_admin approve remove",
      }),
    },
  );
  assertCheck(
    checks,
    "t139_human_admin_approves_remove_request",
    decideRemoveRes.status === 200 && decideRemoveRes.json?.status === "approved",
    `status=${decideRemoveRes.status} req_status=${decideRemoveRes.json?.status}`,
  );

  const membersAfterRemove = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/members`,
    { headers: padminSess.readHeaders },
  );
  const aliceGoneAfterRemove = !(membersAfterRemove.json?.members || []).some(
    (m) => m.subject_uid === aliceUid,
  );
  const activityAfterRemove = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/activity`,
    { headers: padminSess.readHeaders },
  );
  const actListRem = activityAfterRemove.json?.activities ?? activityAfterRemove.json?.items ?? [];
  const hasRemoveActivity = actListRem.some(
    (a) =>
      a.action === "project.member_removed_by_agent" &&
      (a.resource_uid === aliceUid || String(a.summary || "").includes(removeReqUid)),
  );
  assertCheck(
    checks,
    "t139_membership_removed_and_traceable_in_activity",
    membersAfterRemove.status === 200 && aliceGoneAfterRemove && hasRemoveActivity,
    `removed=${aliceGoneAfterRemove} activity_found=${hasRemoveActivity}`,
  );

  // 13. Emergency revoke -> BOTH active REST & MCP tokens immediately rejected!
  const emergRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/agents/${encodeURIComponent(agentUid)}/emergency-revoke`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({}),
    },
  );
  assertCheck(
    checks,
    "t139_emergency_revoke_200",
    emergRes.status === 200 && emergRes.json?.status === "revoked",
    `status=${emergRes.status} agent_status=${emergRes.json?.status}`,
  );

  const restAfterEmerg = await callRestMeta(restSecret2);
  assertCheck(
    checks,
    "t139_emergency_revoke_rejects_rest_401",
    restAfterEmerg.status === 401 || restAfterEmerg.status === 403,
    `status=${restAfterEmerg.status} code=${restAfterEmerg.json?.code}`,
  );

  const mcpAfterEmergProbe = new NookrelMcpClient({ baseUrl: liveMcpUrl, token: mcpSecret2, locale: "en" });
  const mcpAfterEmerg = await mcpAfterEmergProbe.postRpc(
    { jsonrpc: "2.0", id: 9201, method: "tools/list", params: {} },
    { sessionId: null, preserveSession: true },
  );
  assertCheck(
    checks,
    "t139_emergency_revoke_rejects_mcp_401",
    mcpAfterEmerg.status === 401 || mcpAfterEmerg.status === 403,
    `status=${mcpAfterEmerg.status} code=${mcpAfterEmerg.json?.code}`,
  );

  if (cfg.useSdk) {
    let sdkRejected = false;
    try {
      await withOfficialSdkClient(liveMcpUrl, mcpSecret2, async (client) => {
        await client.listTools();
      });
    } catch {
      sdkRejected = true;
    }
    assertCheck(
      checks,
      "t139_emergency_revoke_rejects_official_sdk",
      sdkRejected,
      `sdk_rejected=${sdkRejected}`,
    );
  }

  // 14. Build strictly redacted output summary & self-audit ZERO secret leakage
  const summary = {
    ok: true,
    base_url: baseUrl,
    project_uid: projectUid,
    agent_uid: agentUid,
    use_sdk: Boolean(cfg.useSdk),
    connection_guide_paths: {
      rest_base_url: connectionGuide.rest_base_url || "",
      mcp_url: connectionGuide.mcp_url || "",
    },
    tokens_redacted: {
      rest_initial: redactSecret(restSecret1),
      rest_short_7d: redactSecret(shortSecret),
      rest_reissued: redactSecret(restSecret2),
      mcp_initial: redactSecret(mcpSecret1),
      mcp_rotated: redactSecret(mcpSecret2),
    },
    member_change_requests: {
      add_request_uid: addReqUid,
      remove_request_uid: removeReqUid,
    },
    total_checks: checks.length + 1,
    checks,
  };

  // Self-verify zero raw secrets exist anywhere in summary before adding final check
  assertOutputSecretsRedacted(summary, allRawSecrets);
  assertCheck(
    checks,
    "t139_output_secrets_redacted_clean",
    true,
    `verified_zero_raw_secrets=${allRawSecrets.size}`,
  );
  summary.total_checks = checks.length;
  assertOutputSecretsRedacted(summary, allRawSecrets);

  return summary;
}

/**
 * Runs the full T140 live Agent Task Dispatch, Preflight, Remind, Headless Logout Pickup,
 * Rate-Limited Dual-Channel Polling, Concurrent REST vs MCP Atomic Claim Race, Lease Renew,
 * Lease Expiry Auto-Reclaim (preserving original task_uid), and Cancelled Task Guardrail suite.
 *
 * Compatible with `--use-sdk` (official `@modelcontextprotocol/sdk` Client + StreamableHTTPClientTransport).
 * Strictly redacts all raw tokens and lease tokens from returned JSON.
 */
export async function verifyT140(cfg) {
  const baseUrl = String(cfg.baseUrl || "http://127.0.0.1:18080").replace(/\/+$/, "");
  const origin = new URL(baseUrl).origin;
  const tag = crypto.randomUUID().slice(0, 6);
  const checks = [];
  const allRawSecrets = new Set();

  const initToken = cfg.initToken || process.env.NK_INIT_TOKEN || process.env.NOOKREL_INIT_TOKEN || "";
  const adminUsername = cfg.username || "root_admin";
  const adminPassword = cfg.password || `T140Admin!${crypto.randomBytes(6).toString("hex")}`;
  const leaseTtlSecs = Number(cfg.leaseTtlSecs ?? 2);
  const leaseWaitMs = Number(cfg.leaseWaitMs ?? 2300);
  if (initToken) allRawSecrets.add(initToken);
  allRawSecrets.add(adminPassword);

  // 1. Check initialization status; bootstrap if needed, then log in as root_admin
  const status0 = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/status`);
  assertCheck(
    checks,
    "t140_auth_status_200",
    status0.status === 200 && typeof status0.json?.initialized === "boolean",
    `status=${status0.status} initialized=${status0.json?.initialized}`,
  );

  if (status0.json?.initialized === false) {
    if (!initToken) {
      throw new Error(
        "Server is uninitialized; provide --init-token (or NK_INIT_TOKEN / NOOKREL_INIT_TOKEN) to bootstrap",
      );
    }
    const setupRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/setup`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: origin },
      body: JSON.stringify({
        init_token: initToken,
        team_name: `Nookrel T140 Team ${tag}`,
        admin_username: adminUsername,
        admin_password: adminPassword,
        visitor_locale: "en",
      }),
    });
    if (setupRes.json?.recovery_credential_once) {
      allRawSecrets.add(String(setupRes.json.recovery_credential_once));
    }
    assertCheck(
      checks,
      "t140_bootstrap_setup_201",
      setupRes.status === 201 && Boolean(setupRes.json?.admin_user_uid),
      `status=${setupRes.status} admin_uid=${setupRes.json?.admin_user_uid || ""}`,
    );
  }

  async function humanLogin(identifier, password) {
    const loginRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/login`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: origin },
      body: JSON.stringify({ identifier, password, visitor_locale: "en" }),
    });
    const cookie = extractCookieHeader(loginRes.setCookies);
    let csrf = loginRes.json?.csrf_token || "";
    let userUid = loginRes.json?.user?.user_uid || "";
    if (cookie && (!csrf || !userUid)) {
      const st = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/status`, {
        headers: { Cookie: cookie },
      });
      csrf = csrf || st.json?.csrf_token || "";
      userUid = userUid || st.json?.user?.user_uid || "";
    }
    return {
      status: loginRes.status,
      cookie,
      csrf,
      userUid,
      readHeaders: { Cookie: cookie, "X-Nookrel-Locale": "en" },
      writeHeaders: {
        "Content-Type": "application/json",
        Origin: origin,
        Cookie: cookie,
        "X-CSRF-Token": csrf,
        "X-Nookrel-Locale": "en",
      },
      csrfOnlyHeaders: {
        Origin: origin,
        Cookie: cookie,
        "X-CSRF-Token": csrf,
        "X-Nookrel-Locale": "en",
      },
    };
  }

  const rootSess = await humanLogin(adminUsername, adminPassword);
  assertCheck(
    checks,
    "t140_root_admin_login_200",
    rootSess.status === 200 && Boolean(rootSess.cookie && rootSess.csrf && rootSess.userUid),
    `status=${rootSess.status} user_uid=${rootSess.userUid}`,
  );

  // 2. Create project
  const createProj = await fetchJsonWithMeta(`${baseUrl}/api/v1/projects`, {
    method: "POST",
    headers: rootSess.writeHeaders,
    body: JSON.stringify({
      name: `T140 Agent Dispatch ${tag}`,
      description: "T140 live dual-channel dispatch, claim race, lease renew & reclaim verification",
    }),
  });
  const projectUid = createProj.json?.project?.project_uid || createProj.json?.project_uid || "";
  assertCheck(
    checks,
    "t140_create_project_201",
    (createProj.status === 201 || createProj.status === 200) && Boolean(projectUid),
    `status=${createProj.status} project_uid=${projectUid}`,
  );

  // 3. Create two Agents via /api/v1/agents/wizard:
  //    - agent_underpriv: granted ONLY `docs` (missing `tasks`)
  //    - agent_worker: granted `tasks` + `docs`, both REST & MCP enabled (starts offline!)
  const underprivWizard = await fetchJsonWithMeta(`${baseUrl}/api/v1/agents/wizard`, {
    method: "POST",
    headers: rootSess.writeHeaders,
    body: JSON.stringify({
      display_name: `agent_underpriv_${tag}`,
      responsibility: "Read-only docs agent missing tasks grant for T140 preflight check",
      owner_user_uid: rootSess.userUid,
      avatar_color: "#f59e0b",
      avatar_initials: "UP",
      locale: "en",
      project_grants: [
        {
          project_uid: projectUid,
          role: "viewer",
          granted_actions: ["docs"],
          allow_export: false,
          allow_delete_own: false,
        },
      ],
      web_login_enabled: false,
      rest_enabled: false,
      mcp_enabled: false,
      approval_policy: "preview",
      quota_rpm: 60,
      quota_daily_calls: 5000,
      can_create_project: false,
    }),
  });
  const underprivUid = underprivWizard.json?.agent?.agent_uid || "";
  assertCheck(
    checks,
    "t140_create_agent_underpriv_201",
    (underprivWizard.status === 201 || underprivWizard.status === 200) && Boolean(underprivUid),
    `status=${underprivWizard.status} agent=${underprivUid}`,
  );

  const workerWizard = await fetchJsonWithMeta(`${baseUrl}/api/v1/agents/wizard`, {
    method: "POST",
    headers: rootSess.writeHeaders,
    body: JSON.stringify({
      display_name: `agent_worker_${tag}`,
      responsibility: "External REST & MCP worker for T140 atomic claim race & lease lifecycle",
      owner_user_uid: rootSess.userUid,
      avatar_color: "#10b981",
      avatar_initials: "WK",
      locale: "en",
      project_grants: [
        {
          project_uid: projectUid,
          role: "editor",
          granted_actions: ["tasks", "docs"],
          allow_export: false,
          allow_delete_own: false,
        },
      ],
      web_login_enabled: false,
      rest_enabled: true,
      mcp_enabled: true,
      approval_policy: "preview",
      quota_rpm: 120,
      quota_daily_calls: 10000,
      can_create_project: false,
    }),
  });
  const workerUid = workerWizard.json?.agent?.agent_uid || "";
  const workerGuide = workerWizard.json?.connection_guide || workerWizard.json?.agent?.connection_guide || {};
  const workerTokens = Array.isArray(workerWizard.json?.issued_tokens_once)
    ? workerWizard.json.issued_tokens_once
    : [];
  const workerRestTok = workerTokens.find((t) => t.channel === "rest")?.raw_token_once || "";
  const workerMcpTok = workerTokens.find((t) => t.channel === "mcp")?.raw_token_once || "";
  if (workerRestTok) allRawSecrets.add(workerRestTok);
  if (workerMcpTok) allRawSecrets.add(workerMcpTok);
  assertCheck(
    checks,
    "t140_create_agent_worker_rest_mcp_201",
    (workerWizard.status === 201 || workerWizard.status === 200) &&
      Boolean(workerUid) &&
      workerRestTok.startsWith("nka_rest_") &&
      workerMcpTok.startsWith("nka_mcp_"),
    `status=${workerWizard.status} agent=${workerUid} rest=${redactSecret(workerRestTok)} mcp=${redactSecret(workerMcpTok)}`,
  );

  const liveRestBaseUrl = resolveGuideUrl(workerGuide.rest_base_url, origin, "/api/v1/ext");
  const liveMcpUrl = resolveGuideUrl(workerGuide.mcp_url, origin, "/mcp");

  // 4. Preflight & dispatch against agent_underpriv (missing `tasks`) -> MUST report missing_categories=["tasks"] & reject 422
  const underprivPayload = {
    agent_uid: underprivUid,
    title: `Underpriv Dispatch ${tag}`,
    goal: "Attempt dispatch to under-privileged agent",
    due_at_ms: Date.now() + 86_400_000,
    allowed_resources: ["srv-01"],
    required_categories: ["tasks", "docs"],
    delivery_requirements: "Summary report",
    dedupe_key: `underpriv:${tag}`,
  };
  const underprivPre = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches/preflight`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify(underprivPayload),
    },
  );
  const preMissing = underprivPre.json?.missing_categories || [];
  assertCheck(
    checks,
    "t140_underpriv_preflight_reports_missing_tasks",
    underprivPre.status === 200 &&
      underprivPre.json?.has_min_permissions === false &&
      Array.isArray(preMissing) &&
      preMissing.includes("tasks"),
    `status=${underprivPre.status} has_min=${underprivPre.json?.has_min_permissions} missing=${preMissing.join(",")}`,
  );

  const underprivCreate = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify(underprivPayload),
    },
  );
  const createMissing =
    underprivCreate.json?.details?.missing_categories ?? underprivCreate.json?.missing_categories ?? [];
  assertCheck(
    checks,
    "t140_underpriv_dispatch_rejected_422_missing_permissions",
    underprivCreate.status === 422 &&
      underprivCreate.json?.code === "AGENT_MISSING_PERMISSIONS" &&
      ((Array.isArray(createMissing) && createMissing.includes("tasks")) ||
        underprivCreate.text.includes("tasks")),
    `status=${underprivCreate.status} code=${underprivCreate.json?.code}`,
  );

  // 5. Preflight offline agent_worker -> offline_warning === true, then dispatch T1
  const t1DedupeKey = "renewal:srv-01:2026-12";
  const t1Payload = {
    agent_uid: workerUid,
    title: `Renew TLS Cert srv-01 ${tag}`,
    goal: "Audit srv-01 certificate chain and prepare renewal execution bundle",
    due_at_ms: Date.now() + 2 * 86_400_000,
    allowed_resources: ["srv-01", "doc-tls-runbook"],
    required_categories: ["tasks", "docs"],
    delivery_requirements: "Structured checklist and verification digest",
    dedupe_key: t1DedupeKey,
  };
  const workerPre = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches/preflight`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify(t1Payload),
    },
  );
  assertCheck(
    checks,
    "t140_worker_offline_preflight_warns_offline_ok_perms",
    workerPre.status === 200 &&
      workerPre.json?.has_min_permissions === true &&
      (workerPre.json?.missing_categories || []).length === 0 &&
      workerPre.json?.offline_warning === true &&
      workerPre.json?.recently_connected === false,
    `status=${workerPre.status} offline_warning=${workerPre.json?.offline_warning} recently_connected=${workerPre.json?.recently_connected}`,
  );

  const createT1 = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify(t1Payload),
    },
  );
  const t1Obj = createT1.json?.dispatch ?? createT1.json;
  const t1Uid = t1Obj?.task_uid || "";
  assertCheck(
    checks,
    "t140_dispatch_t1_201_todo_and_waiting_pickup",
    (createT1.status === 201 || createT1.status === 200) &&
      Boolean(t1Uid) &&
      t1Obj?.task_status === "todo" &&
      t1Obj?.execution_state === "waiting_pickup" &&
      t1Obj?.lease_generation === 0,
    `status=${createT1.status} task=${t1Uid} task_status=${t1Obj?.task_status} exec=${t1Obj?.execution_state} gen=${t1Obj?.lease_generation}`,
  );

  // 6. Duplicate dispatch with same dedupe_key (without confirm_duplicate) -> 409 DUPLICATE_AGENT_TASK listing T1
  const dupT1 = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify(t1Payload),
    },
  );
  const dupCandidates = dupT1.json?.details?.duplicate_tasks ?? dupT1.json?.duplicate_tasks ?? [];
  const dupListsT1 =
    (Array.isArray(dupCandidates) && dupCandidates.some((c) => c.task_uid === t1Uid)) ||
    dupT1.text.includes(t1Uid);
  assertCheck(
    checks,
    "t140_duplicate_dedupe_key_rejected_409_listing_t1",
    dupT1.status === 409 && dupT1.json?.code === "DUPLICATE_AGENT_TASK" && dupListsT1,
    `status=${dupT1.status} code=${dupT1.json?.code} lists_t1=${dupListsT1}`,
  );

  // 7. Remind T1 -> remind_count === 1
  const remindT1 = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches/${encodeURIComponent(t1Uid)}/remind`,
    {
      method: "POST",
      headers: rootSess.csrfOnlyHeaders,
    },
  );
  const remT1Obj = remindT1.json?.dispatch ?? remindT1.json;
  assertCheck(
    checks,
    "t140_remind_t1_increments_count_to_1",
    remindT1.status === 200 && remT1Obj?.remind_count === 1,
    `status=${remindT1.status} remind_count=${remT1Obj?.remind_count}`,
  );

  // 8. Log out ALL browser/human sessions to prove headless external pickup after browser closes!
  const logoutAll = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/logout-all`, {
    method: "POST",
    headers: rootSess.csrfOnlyHeaders,
  });
  const statusAfterLogout = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/status`, {
    headers: { Cookie: rootSess.cookie },
  });
  assertCheck(
    checks,
    "t140_logout_all_human_sessions_headless_pickup_ready",
    logoutAll.status === 200 && statusAfterLogout.json?.authenticated === false,
    `logout_status=${logoutAll.status} authenticated=${statusAfterLogout.json?.authenticated}`,
  );

  // Helpers for REST and MCP/SDK poll, claim, renew
  async function restPoll() {
    const qs = new URLSearchParams({ project_uid: projectUid, limit: "20" });
    return fetchJsonWithMeta(`${liveRestBaseUrl}/agent/tasks/poll?${qs.toString()}`, {
      method: "GET",
      headers: {
        Authorization: `Bearer ${workerRestTok}`,
        "X-Nookrel-Locale": "en",
      },
    });
  }

  async function restClaim(taskUid, holderId, ttlSecs) {
    return fetchJsonWithMeta(
      `${liveRestBaseUrl}/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}/claim`,
      {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${workerRestTok}`,
          "X-Nookrel-Locale": "en",
        },
        body: JSON.stringify({ holder_id: holderId, lease_ttl_secs: ttlSecs }),
      },
    );
  }

  async function restRenew(taskUid, leaseToken, leaseGeneration, ttlSecs) {
    return fetchJsonWithMeta(
      `${liveRestBaseUrl}/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}/renew`,
      {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${workerRestTok}`,
          "X-Nookrel-Locale": "en",
        },
        body: JSON.stringify({
          lease_token: leaseToken,
          lease_generation: leaseGeneration,
          lease_ttl_secs: ttlSecs,
        }),
      },
    );
  }

  async function withWorkerMcp(fn) {
    if (cfg.useSdk) {
      return withOfficialSdkClient(liveMcpUrl, workerMcpTok, async (client) => {
        const call = async (name, args) =>
          parseMcpToolResult(await client.callTool({ name, arguments: args }));
        return fn(call, "official-sdk");
      });
    }
    const mcp = new NookrelMcpClient({ baseUrl: liveMcpUrl, token: workerMcpTok, locale: "en" });
    const init = await mcp.initialize("2025-11-25");
    if (init.status !== 200 || !mcp.sessionId) {
      throw new Error(`T140 MCP initialize failed: status=${init.status}`);
    }
    await mcp.sendInitialized();
    try {
      const call = async (name, args) => parseMcpToolResult(await mcp.callTool(name, args));
      return await fn(call, "native");
    } finally {
      await mcp.disconnect();
    }
  }

  // 9. Poll via BOTH REST (checking rate-limit headers) & MCP/SDK -> both see T1 waiting_pickup
  const restPoll1 = await restPoll();
  const restItems1 = restPoll1.json?.items || [];
  const restSeesT1 = restItems1.some(
    (it) => it.task_uid === t1Uid && it.execution_state === "waiting_pickup",
  );
  const rlLimit = restPoll1.headers["x-ratelimit-limit"];
  const rlRemaining = restPoll1.headers["x-ratelimit-remaining"];
  const hasRateLimitHeaders =
    rlLimit !== undefined &&
    rlRemaining !== undefined &&
    Number.isFinite(Number(rlLimit)) &&
    Number.isFinite(Number(rlRemaining));
  assertCheck(
    checks,
    "t140_rest_poll_sees_t1_and_rate_limit_headers",
    restPoll1.status === 200 && restSeesT1 && hasRateLimitHeaders,
    `status=${restPoll1.status} sees_t1=${restSeesT1} limit=${rlLimit} remaining=${rlRemaining} poll_after=${restPoll1.json?.poll_after_secs}`,
  );

  let mcpTransportLabel = cfg.useSdk ? "official-sdk" : "native";
  let winnerChannel = "";
  let winnerLeaseToken = "";
  let winnerLeaseGen = 0;
  let winnerExpiresAtMs = 0;
  let reclaimChannel = "";
  let reclaimLeaseToken = "";
  let reclaimLeaseGen = 0;

  await withWorkerMcp(async (callMcp, transportLabel) => {
    mcpTransportLabel = transportLabel;
    const mcpPoll1 = await callMcp("nookrel.agent.tasks.poll", {
      project_uid: projectUid,
      limit: 20,
    });
    const mcpItems1 =
      mcpPoll1.payload?.data?.items ??
      (Array.isArray(mcpPoll1.payload?.data) ? mcpPoll1.payload.data : []);
    const mcpSeesT1 = mcpItems1.some(
      (it) => it.task_uid === t1Uid && it.execution_state === "waiting_pickup",
    );
    assertCheck(
      checks,
      "t140_mcp_poll_sees_t1_waiting_pickup",
      !mcpPoll1.isError && mcpSeesT1,
      `transport=${transportLabel} isError=${mcpPoll1.isError} sees_t1=${mcpSeesT1} count=${mcpItems1.length}`,
    );

    // 10. Concurrent cross-channel claim race (Promise.all: REST vs MCP/SDK simultaneously!)
    const [restRaceRaw, mcpRaceRaw] = await Promise.all([
      restClaim(t1Uid, `rest-runner-${tag}`, leaseTtlSecs),
      callMcp("nookrel.agent.tasks.claim", {
        project_uid: projectUid,
        task_uid: t1Uid,
        holder_id: `mcp-runner-${tag}`,
        lease_ttl_secs: leaseTtlSecs,
      }),
    ]);

    const restRaceOk = restRaceRaw.status === 200 || restRaceRaw.status === 201;
    const restReceipt = restRaceOk ? (restRaceRaw.json?.receipt ?? restRaceRaw.json) : null;
    const restErrCode = restRaceOk ? "" : restRaceRaw.json?.code || "";

    const mcpRaceOk = !mcpRaceRaw.isError;
    const mcpReceipt = mcpRaceOk
      ? (mcpRaceRaw.payload?.data?.receipt ?? mcpRaceRaw.payload?.data ?? mcpRaceRaw.payload)
      : null;
    const mcpErrCode = mcpRaceOk ? "" : extractMcpErrorCode(mcpRaceRaw);

    if (restReceipt?.lease_token) allRawSecrets.add(String(restReceipt.lease_token));
    if (mcpReceipt?.lease_token) allRawSecrets.add(String(mcpReceipt.lease_token));

    const exactlyOneWon = (restRaceOk && !mcpRaceOk) || (!restRaceOk && mcpRaceOk);
    const winnerReceipt = restRaceOk ? restReceipt : mcpReceipt;
    winnerChannel = restRaceOk ? "rest" : "mcp";
    const loserIsAlreadyHeld = restRaceOk
      ? mcpErrorMatchesCode(mcpRaceRaw, "LEASE_ALREADY_HELD")
      : restRaceRaw.status === 409 && restErrCode === "LEASE_ALREADY_HELD";

    winnerLeaseToken = String(winnerReceipt?.lease_token || "");
    winnerLeaseGen = Number(winnerReceipt?.lease_generation ?? 0);
    winnerExpiresAtMs = Number(winnerReceipt?.lease_expires_at_ms ?? 0);

    assertCheck(
      checks,
      "t140_concurrent_rest_vs_mcp_claim_race_strictly_one_winner",
      exactlyOneWon &&
        loserIsAlreadyHeld &&
        winnerLeaseGen === 1 &&
        winnerReceipt?.execution_state === "claimed" &&
        winnerReceipt?.task_status === "in_progress" &&
        winnerReceipt?.task_uid === t1Uid &&
        Boolean(winnerLeaseToken),
      `winner=${winnerChannel} gen=${winnerLeaseGen} rest_status=${restRaceRaw.status}/${restErrCode} mcp_ok=${mcpRaceOk}/${mcpErrCode} lease=${redactSecret(winnerLeaseToken)}`,
    );

    // 11. Winner renews lease once (lease_generation === 1, short lease_ttl_secs) -> succeeds!
    let renew1Ok = false;
    let renew1Gen = 0;
    let renew1Exp = 0;
    if (winnerChannel === "rest") {
      const r = await restRenew(t1Uid, winnerLeaseToken, winnerLeaseGen, leaseTtlSecs);
      const rec = r.json?.receipt ?? r.json;
      renew1Ok = r.status === 200;
      renew1Gen = Number(rec?.lease_generation ?? 0);
      renew1Exp = Number(rec?.lease_expires_at_ms ?? 0);
    } else {
      const r = await callMcp("nookrel.agent.tasks.renew", {
        project_uid: projectUid,
        task_uid: t1Uid,
        lease_token: winnerLeaseToken,
        lease_generation: winnerLeaseGen,
        lease_ttl_secs: leaseTtlSecs,
      });
      const rec = r.payload?.data?.receipt ?? r.payload?.data ?? r.payload;
      renew1Ok = !r.isError;
      renew1Gen = Number(rec?.lease_generation ?? 0);
      renew1Exp = Number(rec?.lease_expires_at_ms ?? 0);
    }
    assertCheck(
      checks,
      "t140_winner_renews_active_lease_ok",
      renew1Ok && renew1Gen === 1 && renew1Exp >= winnerExpiresAtMs,
      `channel=${winnerChannel} gen=${renew1Gen} ok=${renew1Ok}`,
    );

    // 12. Wait for the short lease to expire (~2.3s live)
    await new Promise((r) => setTimeout(r, leaseWaitMs));

    // 13. Old holder tries to renew expired lease (lease_generation === 1) -> MUST FAIL (LEASE_EXPIRED_OR_STALE)
    let expiredRenewRejected = false;
    let expiredRenewDetail = "";
    if (winnerChannel === "rest") {
      const r = await restRenew(t1Uid, winnerLeaseToken, winnerLeaseGen, leaseTtlSecs);
      expiredRenewRejected = r.status === 409 && r.json?.code === "LEASE_EXPIRED_OR_STALE";
      expiredRenewDetail = `rest status=${r.status} code=${r.json?.code}`;
    } else {
      const r = await callMcp("nookrel.agent.tasks.renew", {
        project_uid: projectUid,
        task_uid: t1Uid,
        lease_token: winnerLeaseToken,
        lease_generation: winnerLeaseGen,
        lease_ttl_secs: leaseTtlSecs,
      });
      expiredRenewRejected = mcpErrorMatchesCode(r, "LEASE_EXPIRED_OR_STALE");
      expiredRenewDetail = `mcp isError=${r.isError} code=${extractMcpErrorCode(r)}`;
    }
    assertCheck(
      checks,
      "t140_expired_lease_renew_rejected_stale",
      expiredRenewRejected,
      expiredRenewDetail,
    );

    // 14. The OTHER channel polls -> sees T1 auto-reclaimed to waiting_pickup (same task_uid === T1), then claims T1!
    reclaimChannel = winnerChannel === "rest" ? "mcp" : "rest";
    let otherPollSeesReclaimed = false;
    let reclaimOk = false;
    let reclaimRec = null;

    if (reclaimChannel === "rest") {
      const p = await restPoll();
      otherPollSeesReclaimed =
        p.status === 200 &&
        (p.json?.items || []).some(
          (it) => it.task_uid === t1Uid && it.execution_state === "waiting_pickup",
        );
      const c = await restClaim(t1Uid, `reclaim-rest-${tag}`, 30);
      reclaimOk = c.status === 200 || c.status === 201;
      reclaimRec = c.json?.receipt ?? c.json;
    } else {
      const p = await callMcp("nookrel.agent.tasks.poll", {
        project_uid: projectUid,
        limit: 20,
      });
      const pItems =
        p.payload?.data?.items ?? (Array.isArray(p.payload?.data) ? p.payload.data : []);
      otherPollSeesReclaimed =
        !p.isError &&
        pItems.some((it) => it.task_uid === t1Uid && it.execution_state === "waiting_pickup");
      const c = await callMcp("nookrel.agent.tasks.claim", {
        project_uid: projectUid,
        task_uid: t1Uid,
        holder_id: `reclaim-mcp-${tag}`,
        lease_ttl_secs: 30,
      });
      reclaimOk = !c.isError;
      reclaimRec = c.payload?.data?.receipt ?? c.payload?.data ?? c.payload;
    }

    reclaimLeaseToken = String(reclaimRec?.lease_token || "");
    reclaimLeaseGen = Number(reclaimRec?.lease_generation ?? 0);
    if (reclaimLeaseToken) allRawSecrets.add(reclaimLeaseToken);

    assertCheck(
      checks,
      "t140_other_channel_poll_sees_auto_reclaimed_t1",
      otherPollSeesReclaimed,
      `channel=${reclaimChannel} sees_reclaimed=${otherPollSeesReclaimed}`,
    );

    assertCheck(
      checks,
      "t140_other_channel_reclaims_same_task_uid_higher_gen",
      reclaimOk &&
        reclaimRec?.task_uid === t1Uid &&
        reclaimLeaseGen >= 2 &&
        reclaimRec?.execution_state === "claimed" &&
        Boolean(reclaimLeaseToken) &&
        reclaimLeaseToken !== winnerLeaseToken,
      `channel=${reclaimChannel} task=${reclaimRec?.task_uid} gen=${reclaimLeaseGen} lease=${redactSecret(reclaimLeaseToken)}`,
    );

    // 15. Old holder tries to renew again with old lease_token / lease_generation === 1 -> MUST FAIL!
    let oldHolderStaleRejected = false;
    let oldHolderDetail = "";
    if (winnerChannel === "rest") {
      const r = await restRenew(t1Uid, winnerLeaseToken, winnerLeaseGen, 30);
      oldHolderStaleRejected = r.status === 409 && r.json?.code === "LEASE_EXPIRED_OR_STALE";
      oldHolderDetail = `rest status=${r.status} code=${r.json?.code}`;
    } else {
      const r = await callMcp("nookrel.agent.tasks.renew", {
        project_uid: projectUid,
        task_uid: t1Uid,
        lease_token: winnerLeaseToken,
        lease_generation: winnerLeaseGen,
        lease_ttl_secs: 30,
      });
      oldHolderStaleRejected = mcpErrorMatchesCode(r, "LEASE_EXPIRED_OR_STALE");
      oldHolderDetail = `mcp isError=${r.isError} code=${extractMcpErrorCode(r)}`;
    }
    assertCheck(
      checks,
      "t140_old_holder_stale_renew_after_reclaim_rejected",
      oldHolderStaleRejected,
      oldHolderDetail,
    );
  });

  // 16. Cancelled task T2: re-login human -> dispatch T2 -> cancel T2 -> hidden from poll, remind & claim rejected 409 TASK_CANCELLED!
  const rootSess2 = await humanLogin(adminUsername, adminPassword);
  assertCheck(
    checks,
    "t140_root_admin_relogin_for_cancel_test_200",
    rootSess2.status === 200 && Boolean(rootSess2.cookie && rootSess2.csrf),
    `status=${rootSess2.status}`,
  );

  const createT2 = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches`,
    {
      method: "POST",
      headers: rootSess2.writeHeaders,
      body: JSON.stringify({
        agent_uid: workerUid,
        title: `Cancel Guardrail Task ${tag}`,
        goal: "Verify cancelled task is excluded from poll, remind, and claim",
        allowed_resources: ["srv-02"],
        required_categories: ["tasks"],
        delivery_requirements: "None",
        dedupe_key: `cancel-guard:${tag}`,
      }),
    },
  );
  const t2Obj = createT2.json?.dispatch ?? createT2.json;
  const t2Uid = t2Obj?.task_uid || "";
  assertCheck(
    checks,
    "t140_dispatch_t2_201",
    (createT2.status === 201 || createT2.status === 200) && Boolean(t2Uid),
    `status=${createT2.status} task=${t2Uid}`,
  );

  const cancelT2 = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(t2Uid)}/cancel`,
    {
      method: "POST",
      headers: rootSess2.csrfOnlyHeaders,
    },
  );
  assertCheck(
    checks,
    "t140_cancel_t2_200",
    cancelT2.status === 200,
    `status=${cancelT2.status}`,
  );

  const restPollAfterCancel = await restPoll();
  const restShowsT2 = (restPollAfterCancel.json?.items || []).some((it) => it.task_uid === t2Uid);
  assertCheck(
    checks,
    "t140_cancelled_t2_excluded_from_rest_poll",
    restPollAfterCancel.status === 200 && !restShowsT2,
    `status=${restPollAfterCancel.status} shows_t2=${restShowsT2}`,
  );

  const remindT2 = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches/${encodeURIComponent(t2Uid)}/remind`,
    {
      method: "POST",
      headers: rootSess2.csrfOnlyHeaders,
    },
  );
  assertCheck(
    checks,
    "t140_cancelled_t2_remind_rejected_409",
    remindT2.status === 409 && remindT2.json?.code === "TASK_CANCELLED",
    `status=${remindT2.status} code=${remindT2.json?.code}`,
  );

  const restClaimT2 = await restClaim(t2Uid, `cancel-rest-${tag}`, 30);
  assertCheck(
    checks,
    "t140_cancelled_t2_rest_claim_rejected_409",
    restClaimT2.status === 409 && restClaimT2.json?.code === "TASK_CANCELLED",
    `status=${restClaimT2.status} code=${restClaimT2.json?.code}`,
  );

  await withWorkerMcp(async (callMcp) => {
    const mcpPollAfterCancel = await callMcp("nookrel.agent.tasks.poll", {
      project_uid: projectUid,
      limit: 20,
    });
    const mcpCancelItems =
      mcpPollAfterCancel.payload?.data?.items ??
      (Array.isArray(mcpPollAfterCancel.payload?.data) ? mcpPollAfterCancel.payload.data : []);
    const mcpShowsT2 = mcpCancelItems.some((it) => it.task_uid === t2Uid);
    assertCheck(
      checks,
      "t140_cancelled_t2_excluded_from_mcp_poll",
      !mcpPollAfterCancel.isError && !mcpShowsT2,
      `shows_t2=${mcpShowsT2}`,
    );

    const mcpClaimT2 = await callMcp("nookrel.agent.tasks.claim", {
      project_uid: projectUid,
      task_uid: t2Uid,
      holder_id: `cancel-mcp-${tag}`,
      lease_ttl_secs: 30,
    });
    assertCheck(
      checks,
      "t140_cancelled_t2_mcp_claim_rejected",
      mcpErrorMatchesCode(mcpClaimT2, "TASK_CANCELLED"),
      `isError=${mcpClaimT2.isError} code=${extractMcpErrorCode(mcpClaimT2)}`,
    );
  });

  // 17. Build strictly redacted summary & self-audit ZERO raw tokens or lease_tokens leaked
  const summary = {
    ok: true,
    base_url: baseUrl,
    project_uid: projectUid,
    underpriv_agent_uid: underprivUid,
    worker_agent_uid: workerUid,
    use_sdk: Boolean(cfg.useSdk),
    mcp_transport: mcpTransportLabel,
    tasks: {
      t1_uid: t1Uid,
      t2_cancelled_uid: t2Uid,
    },
    claim_race: {
      winner_channel: winnerChannel,
      winner_lease_generation: winnerLeaseGen,
      reclaim_channel: reclaimChannel,
      reclaim_lease_generation: reclaimLeaseGen,
    },
    secrets_redacted: {
      worker_rest_token: redactSecret(workerRestTok),
      worker_mcp_token: redactSecret(workerMcpTok),
      initial_lease_token: redactSecret(winnerLeaseToken),
      reclaimed_lease_token: redactSecret(reclaimLeaseToken),
    },
    total_checks: checks.length + 1,
    checks,
  };

  assertOutputSecretsRedacted(summary, allRawSecrets);
  assertCheck(
    checks,
    "t140_output_secrets_and_lease_tokens_redacted_clean",
    true,
    `verified_zero_raw_secrets=${allRawSecrets.size}`,
  );
  summary.total_checks = checks.length;
  assertOutputSecretsRedacted(summary, allRawSecrets);

  return summary;
}

/**
 * Runs the full T141 live Agent Task Dispatch Lifecycle verification suite:
 * - Scenario 1: Progress reporting + secret sanitization across comments & project activity
 * - Scenario 2: Approval pause releases lease -> sleep past original TTL -> NO re-dispatch ->
 *   human approve -> old lease rejected -> new MCP/SDK claim & progress succeeds
 * - Scenario 3: Rejected approval -> blocked + assigner notified
 * - Scenario 4: Block / missing_permission via MCP -> blocked + lease released
 * - Scenario 5: Reassign / Cancel / Archive / Emergency-Revoke immediately cut off old executor
 *
 * Compatible with `--use-sdk` (official `@modelcontextprotocol/sdk` Client + StreamableHTTPClientTransport).
 * Strictly redacts all raw tokens, lease tokens, and canary secrets from output JSON.
 */
export async function verifyT141(cfg) {
  const baseUrl = String(cfg.baseUrl || "http://127.0.0.1:18080").replace(/\/+$/, "");
  const origin = new URL(baseUrl).origin;
  const tag = crypto.randomUUID().slice(0, 6);
  const checks = [];
  const allRawSecrets = new Set();

  const initToken = cfg.initToken || process.env.NK_INIT_TOKEN || process.env.NOOKREL_INIT_TOKEN || "";
  const adminUsername = cfg.username || "root_admin";
  const adminPassword = cfg.password || `T141Admin!${crypto.randomBytes(6).toString("hex")}`;
  const leaseTtlSecs = Number(cfg.leaseTtlSecs ?? 2);
  const leaseWaitMs = Number(cfg.leaseWaitMs ?? 2300);
  const canarySecret = ["nka", "rest", "SECRET_LEAK_TEST_9999"].join("_");
  if (initToken) allRawSecrets.add(initToken);
  allRawSecrets.add(adminPassword);
  allRawSecrets.add(canarySecret);

  // 0. Bootstrap / login as root_admin
  const status0 = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/status`);
  assertCheck(
    checks,
    "t141_auth_status_200",
    status0.status === 200 && typeof status0.json?.initialized === "boolean",
    `status=${status0.status} initialized=${status0.json?.initialized}`,
  );

  if (status0.json?.initialized === false) {
    if (!initToken) {
      throw new Error(
        "Server is uninitialized; provide --init-token (or NK_INIT_TOKEN / NOOKREL_INIT_TOKEN) to bootstrap",
      );
    }
    const setupRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/setup`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: origin },
      body: JSON.stringify({
        init_token: initToken,
        team_name: `Nookrel T141 Team ${tag}`,
        admin_username: adminUsername,
        admin_password: adminPassword,
        visitor_locale: "en",
      }),
    });
    if (setupRes.json?.recovery_credential_once) {
      allRawSecrets.add(String(setupRes.json.recovery_credential_once));
    }
    assertCheck(
      checks,
      "t141_bootstrap_setup_201",
      setupRes.status === 201 && Boolean(setupRes.json?.admin_user_uid),
      `status=${setupRes.status} admin_uid=${setupRes.json?.admin_user_uid || ""}`,
    );
  }

  async function humanLogin(identifier, password) {
    const loginRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/login`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: origin },
      body: JSON.stringify({ identifier, password, visitor_locale: "en" }),
    });
    const cookie = extractCookieHeader(loginRes.setCookies);
    let csrf = loginRes.json?.csrf_token || "";
    let userUid = loginRes.json?.user?.user_uid || "";
    if (cookie && (!csrf || !userUid)) {
      const st = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/status`, {
        headers: { Cookie: cookie },
      });
      csrf = csrf || st.json?.csrf_token || "";
      userUid = userUid || st.json?.user?.user_uid || "";
    }
    return {
      status: loginRes.status,
      cookie,
      csrf,
      userUid,
      readHeaders: { Cookie: cookie, "X-Nookrel-Locale": "en" },
      writeHeaders: {
        "Content-Type": "application/json",
        Origin: origin,
        Cookie: cookie,
        "X-CSRF-Token": csrf,
        "X-Nookrel-Locale": "en",
      },
      csrfOnlyHeaders: {
        Origin: origin,
        Cookie: cookie,
        "X-CSRF-Token": csrf,
        "X-Nookrel-Locale": "en",
      },
    };
  }

  const rootSess = await humanLogin(adminUsername, adminPassword);
  assertCheck(
    checks,
    "t141_root_admin_login_200",
    rootSess.status === 200 && Boolean(rootSess.cookie && rootSess.csrf && rootSess.userUid),
    `status=${rootSess.status} user_uid=${rootSess.userUid}`,
  );

  // Create two projects: projMain and projArch
  const pMainRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/projects`, {
    method: "POST",
    headers: rootSess.writeHeaders,
    body: JSON.stringify({
      name: `T141 Main ${tag}`,
      description: "T141 main lifecycle project",
    }),
  });
  const projMain = pMainRes.json?.project?.project_uid || pMainRes.json?.project_uid || "";
  assertCheck(
    checks,
    "t141_create_proj_main_201",
    (pMainRes.status === 201 || pMainRes.status === 200) && Boolean(projMain),
    `status=${pMainRes.status} project=${projMain}`,
  );

  const pArchRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/projects`, {
    method: "POST",
    headers: rootSess.writeHeaders,
    body: JSON.stringify({
      name: `T141 Archive ${tag}`,
      description: "T141 archive cutoff project",
    }),
  });
  const projArch = pArchRes.json?.project?.project_uid || pArchRes.json?.project_uid || "";
  assertCheck(
    checks,
    "t141_create_proj_arch_201",
    (pArchRes.status === 201 || pArchRes.status === 200) && Boolean(projArch),
    `status=${pArchRes.status} project=${projArch}`,
  );

  // Create two Agents (agentA on projMain + projArch; agentB on projMain), both with tasks + REST + MCP
  async function createWorkerAgent(name, projectUids) {
    const res = await fetchJsonWithMeta(`${baseUrl}/api/v1/agents/wizard`, {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({
        display_name: `${name}_${tag}`,
        responsibility: `T141 lifecycle worker ${name}`,
        owner_user_uid: rootSess.userUid,
        avatar_color: name === "agentA" ? "#2563eb" : "#8b5cf6",
        avatar_initials: name === "agentA" ? "AA" : "AB",
        locale: "en",
        project_grants: projectUids.map((puid) => ({
          project_uid: puid,
          role: "editor",
          granted_actions: ["tasks", "docs"],
          allow_export: false,
          allow_delete_own: false,
        })),
        web_login_enabled: false,
        rest_enabled: true,
        mcp_enabled: true,
        approval_policy: "preview",
        quota_rpm: 120,
        quota_daily_calls: 10000,
        can_create_project: false,
      }),
    });
    const uid = res.json?.agent?.agent_uid || "";
    const guide = res.json?.connection_guide || res.json?.agent?.connection_guide || {};
    const toks = Array.isArray(res.json?.issued_tokens_once) ? res.json.issued_tokens_once : [];
    const restTok = toks.find((t) => t.channel === "rest")?.raw_token_once || "";
    const mcpTok = toks.find((t) => t.channel === "mcp")?.raw_token_once || "";
    if (restTok) allRawSecrets.add(restTok);
    if (mcpTok) allRawSecrets.add(mcpTok);
    return { status: res.status, uid, restTok, mcpTok, guide };
  }

  const agentA = await createWorkerAgent("agentA", [projMain, projArch]);
  assertCheck(
    checks,
    "t141_create_agent_a_201",
    (agentA.status === 201 || agentA.status === 200) &&
      Boolean(agentA.uid) &&
      agentA.restTok.startsWith("nka_rest_") &&
      agentA.mcpTok.startsWith("nka_mcp_"),
    `status=${agentA.status} agent=${agentA.uid} rest=${redactSecret(agentA.restTok)} mcp=${redactSecret(agentA.mcpTok)}`,
  );

  const agentB = await createWorkerAgent("agentB", [projMain]);
  assertCheck(
    checks,
    "t141_create_agent_b_201",
    (agentB.status === 201 || agentB.status === 200) &&
      Boolean(agentB.uid) &&
      agentB.restTok.startsWith("nka_rest_") &&
      agentB.mcpTok.startsWith("nka_mcp_"),
    `status=${agentB.status} agent=${agentB.uid} rest=${redactSecret(agentB.restTok)} mcp=${redactSecret(agentB.mcpTok)}`,
  );

  const liveRestBaseUrl = resolveGuideUrl(agentA.guide.rest_base_url, origin, "/api/v1/ext");
  const liveMcpUrl = resolveGuideUrl(agentA.guide.mcp_url, origin, "/mcp");

  // Helpers
  async function dispatchTask(projectUid, agentUid, title, dedupeKey) {
    const res = await fetchJsonWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches`,
      {
        method: "POST",
        headers: rootSess.writeHeaders,
        body: JSON.stringify({
          agent_uid: agentUid,
          title,
          goal: `Execute ${title}`,
          allowed_resources: ["srv-01"],
          required_categories: ["tasks"],
          delivery_requirements: "Sanitized summary",
          dedupe_key: dedupeKey,
        }),
      },
    );
    const obj = res.json?.dispatch ?? res.json;
    return { status: res.status, obj, taskUid: obj?.task_uid || "" };
  }

  async function restCall(token, method, subPath, bodyObj = undefined) {
    const init = {
      method,
      headers: {
        Authorization: `Bearer ${token}`,
        "X-Nookrel-Locale": "en",
        ...(bodyObj !== undefined ? { "Content-Type": "application/json" } : {}),
      },
      ...(bodyObj !== undefined ? { body: JSON.stringify(bodyObj) } : {}),
    };
    return fetchJsonWithMeta(`${liveRestBaseUrl}${subPath}`, init);
  }

  async function withAgentMcp(mcpToken, fn) {
    if (cfg.useSdk) {
      return withOfficialSdkClient(liveMcpUrl, mcpToken, async (client) => {
        const call = async (name, args) =>
          parseMcpToolResult(await client.callTool({ name, arguments: args }));
        return fn(call, "official-sdk");
      });
    }
    const mcp = new NookrelMcpClient({ baseUrl: liveMcpUrl, token: mcpToken, locale: "en" });
    const init = await mcp.initialize("2025-11-25");
    if (init.status !== 200 || !mcp.sessionId) {
      throw new Error(`T141 MCP initialize failed: status=${init.status}`);
    }
    await mcp.sendInitialized();
    try {
      const call = async (name, args) => parseMcpToolResult(await mcp.callTool(name, args));
      return await fn(call, "native");
    } finally {
      await mcp.disconnect();
    }
  }

  const unwrapMcpData = (parsed) =>
    parsed?.payload?.data?.dispatch ??
    parsed?.payload?.data?.receipt ??
    parsed?.payload?.data ??
    parsed?.payload;

  // =========================================================================
  // Scenario 1: Progress + Sanitization across REST, Comments & Activity
  // =========================================================================
  const dT1 = await dispatchTask(projMain, agentA.uid, `T141 Progress+Approval ${tag}`, `t141-t1-${tag}`);
  const t1Uid = dT1.taskUid;
  assertCheck(
    checks,
    "t141_s1_dispatch_t1_201",
    (dT1.status === 201 || dT1.status === 200) && Boolean(t1Uid),
    `status=${dT1.status} task=${t1Uid}`,
  );

  const t1Claim1 = await restCall(
    agentA.restTok,
    "POST",
    `/projects/${encodeURIComponent(projMain)}/tasks/${encodeURIComponent(t1Uid)}/claim`,
    { holder_id: `rest-a-${tag}`, lease_ttl_secs: leaseTtlSecs },
  );
  const t1Rec1 = t1Claim1.json?.receipt ?? t1Claim1.json;
  const t1Lease1 = String(t1Rec1?.lease_token || "");
  const t1Gen1 = Number(t1Rec1?.lease_generation ?? 0);
  if (t1Lease1) allRawSecrets.add(t1Lease1);
  assertCheck(
    checks,
    "t141_s1_claim_t1_rest_ok",
    (t1Claim1.status === 200 || t1Claim1.status === 201) && t1Gen1 === 1 && Boolean(t1Lease1),
    `status=${t1Claim1.status} gen=${t1Gen1} lease=${redactSecret(t1Lease1)}`,
  );

  const t1Prog1 = await restCall(
    agentA.restTok,
    "POST",
    `/projects/${encodeURIComponent(projMain)}/tasks/${encodeURIComponent(t1Uid)}/progress`,
    {
      lease_token: t1Lease1,
      lease_generation: t1Gen1,
      percent: 40,
      summary: `Checking upstream with token ${canarySecret} step 1`,
      step_name: "inspect",
    },
  );
  const t1Prog1Obj = t1Prog1.json?.dispatch ?? t1Prog1.json;
  assertCheck(
    checks,
    "t141_s1_rest_progress_running_and_sanitized",
    t1Prog1.status === 200 &&
      t1Prog1Obj?.execution_state === "running" &&
      t1Prog1Obj?.progress_percent === 40 &&
      String(t1Prog1Obj?.last_progress_summary || "").includes("[REDACTED]") &&
      !t1Prog1.text.includes(canarySecret),
    `status=${t1Prog1.status} state=${t1Prog1Obj?.execution_state} pct=${t1Prog1Obj?.progress_percent} leaked=${t1Prog1.text.includes(canarySecret)}`,
  );

  const t1Comments = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projMain)}/comments?${new URLSearchParams({
      resource_type: "task",
      resource_uid: t1Uid,
    }).toString()}`,
    { headers: rootSess.readHeaders },
  );
  assertCheck(
    checks,
    "t141_s1_task_comments_sanitized_no_raw_secret",
    t1Comments.status === 200 &&
      t1Comments.text.includes("[REDACTED]") &&
      !t1Comments.text.includes(canarySecret),
    `status=${t1Comments.status} has_redacted=${t1Comments.text.includes("[REDACTED]")} leaked=${t1Comments.text.includes(canarySecret)}`,
  );

  const projMainAct = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projMain)}/activity`,
    { headers: rootSess.readHeaders },
  );
  assertCheck(
    checks,
    "t141_s1_project_activity_sanitized_no_raw_secret",
    projMainAct.status === 200 &&
      projMainAct.text.includes("[REDACTED]") &&
      !projMainAct.text.includes(canarySecret),
    `status=${projMainAct.status} has_redacted=${projMainAct.text.includes("[REDACTED]")} leaked=${projMainAct.text.includes(canarySecret)}`,
  );

  // =========================================================================
  // Scenario 2: Approval Pause -> Wait Past Original TTL -> NO Re-dispatch ->
  //             Human Approve -> Old Lease Rejected -> New MCP/SDK Claim & Progress
  // =========================================================================
  const t1Pause = await restCall(
    agentA.restTok,
    "POST",
    `/projects/${encodeURIComponent(projMain)}/tasks/${encodeURIComponent(t1Uid)}/pause-approval`,
    {
      lease_token: t1Lease1,
      lease_generation: t1Gen1,
      approval_uid: "apr_live_ok_1",
      summary: "Waiting for write approval on T1",
    },
  );
  const t1PauseObj = t1Pause.json?.dispatch ?? t1Pause.json;
  assertCheck(
    checks,
    "t141_s2_pause_approval_releases_lease_keeps_in_progress",
    t1Pause.status === 200 &&
      t1PauseObj?.execution_state === "waiting_approval" &&
      t1PauseObj?.task_status === "in_progress" &&
      t1PauseObj?.pending_approval_uid === "apr_live_ok_1" &&
      (t1PauseObj?.lease_expires_at_ms === null || t1PauseObj?.lease_expires_at_ms === undefined),
    `status=${t1Pause.status} exec=${t1PauseObj?.execution_state} task_status=${t1PauseObj?.task_status}`,
  );

  // Sleep past the original 2s lease TTL!
  await new Promise((r) => setTimeout(r, leaseWaitMs));

  const restPollPaused = await restCall(
    agentA.restTok,
    "GET",
    `/agent/tasks/poll?${new URLSearchParams({ project_uid: projMain, limit: "20" }).toString()}`,
  );
  const restShowsPausedT1 = (restPollPaused.json?.items || []).some((it) => it.task_uid === t1Uid);
  assertCheck(
    checks,
    "t141_s2_rest_poll_does_not_redispatch_waiting_approval",
    restPollPaused.status === 200 && !restShowsPausedT1,
    `status=${restPollPaused.status} shows_t1=${restShowsPausedT1}`,
  );

  let mcpTransportLabel = cfg.useSdk ? "official-sdk" : "native";
  await withAgentMcp(agentA.mcpTok, async (callMcp, transportLabel) => {
    mcpTransportLabel = transportLabel;
    const mcpPollPaused = await callMcp("nookrel.agent.tasks.poll", {
      project_uid: projMain,
      limit: 20,
    });
    const mcpItems =
      mcpPollPaused.payload?.data?.items ??
      (Array.isArray(mcpPollPaused.payload?.data) ? mcpPollPaused.payload.data : []);
    const mcpShowsPausedT1 = mcpItems.some((it) => it.task_uid === t1Uid);
    assertCheck(
      checks,
      "t141_s2_mcp_poll_does_not_redispatch_waiting_approval",
      !mcpPollPaused.isError && !mcpShowsPausedT1,
      `transport=${transportLabel} shows_t1=${mcpShowsPausedT1}`,
    );
  });

  // Old lease holder tries progress while waiting_approval -> REJECTED!
  const oldProgWhilePaused = await restCall(
    agentA.restTok,
    "POST",
    `/projects/${encodeURIComponent(projMain)}/tasks/${encodeURIComponent(t1Uid)}/progress`,
    {
      lease_token: t1Lease1,
      lease_generation: t1Gen1,
      percent: 55,
      summary: "Should fail while paused",
    },
  );
  assertCheck(
    checks,
    "t141_s2_old_lease_rejected_while_waiting_approval",
    oldProgWhilePaused.status === 409 || oldProgWhilePaused.status === 403,
    `status=${oldProgWhilePaused.status} code=${oldProgWhilePaused.json?.code}`,
  );

  // Human approves via approval-outcome -> transitions to waiting_pickup
  const approveT1 = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projMain)}/agent-dispatches/${encodeURIComponent(t1Uid)}/approval-outcome`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({
        approval_uid: "apr_live_ok_1",
        approved: true,
        reason: "Approved in T141 live test",
      }),
    },
  );
  const approveT1Obj = approveT1.json?.dispatch ?? approveT1.json;
  assertCheck(
    checks,
    "t141_s2_human_approve_transitions_to_waiting_pickup",
    approveT1.status === 200 &&
      approveT1Obj?.execution_state === "waiting_pickup" &&
      approveT1Obj?.task_status === "in_progress",
    `status=${approveT1.status} exec=${approveT1Obj?.execution_state}`,
  );

  // Old lease holder STILL rejected after approval!
  const oldProgAfterApprove = await restCall(
    agentA.restTok,
    "POST",
    `/projects/${encodeURIComponent(projMain)}/tasks/${encodeURIComponent(t1Uid)}/progress`,
    {
      lease_token: t1Lease1,
      lease_generation: t1Gen1,
      percent: 60,
      summary: "Old lease must stay rejected after approval",
    },
  );
  assertCheck(
    checks,
    "t141_s2_old_lease_still_rejected_after_approval",
    oldProgAfterApprove.status === 409 || oldProgAfterApprove.status === 403,
    `status=${oldProgAfterApprove.status} code=${oldProgAfterApprove.json?.code}`,
  );

  // Official SDK / MCP claims T1 with new lease_generation & reports progress 80%
  let t1Gen2 = 0;
  let t1Lease2 = "";
  await withAgentMcp(agentA.mcpTok, async (callMcp) => {
    const claim2 = await callMcp("nookrel.agent.tasks.claim", {
      project_uid: projMain,
      task_uid: t1Uid,
      holder_id: `mcp-resume-${tag}`,
      lease_ttl_secs: 30,
    });
    const rec2 = unwrapMcpData(claim2);
    t1Lease2 = String(rec2?.lease_token || "");
    t1Gen2 = Number(rec2?.lease_generation ?? 0);
    if (t1Lease2) allRawSecrets.add(t1Lease2);
    assertCheck(
      checks,
      "t141_s2_mcp_reclaims_t1_after_approval_new_generation",
      !claim2.isError && t1Gen2 > t1Gen1 && Boolean(t1Lease2) && t1Lease2 !== t1Lease1,
      `isError=${claim2.isError} gen=${t1Gen2} lease=${redactSecret(t1Lease2)}`,
    );

    const prog2 = await callMcp("nookrel.agent.tasks.progress", {
      project_uid: projMain,
      task_uid: t1Uid,
      lease_token: t1Lease2,
      lease_generation: t1Gen2,
      percent: 80,
      summary: "Resumed execution via MCP after approval",
      step_name: "apply",
    });
    const prog2Obj = unwrapMcpData(prog2);
    assertCheck(
      checks,
      "t141_s2_mcp_progress_80_succeeds",
      !prog2.isError &&
        prog2Obj?.execution_state === "running" &&
        prog2Obj?.progress_percent === 80,
      `isError=${prog2.isError} state=${prog2Obj?.execution_state} pct=${prog2Obj?.progress_percent}`,
    );
  });

  // =========================================================================
  // Scenario 3: Rejected Approval -> Blocked + Assigner Notified
  // =========================================================================
  const dT2 = await dispatchTask(projMain, agentA.uid, `T141 RejectApproval ${tag}`, `t141-t2-${tag}`);
  const t2Uid = dT2.taskUid;
  assertCheck(
    checks,
    "t141_s3_dispatch_t2_201",
    (dT2.status === 201 || dT2.status === 200) && Boolean(t2Uid),
    `status=${dT2.status} task=${t2Uid}`,
  );

  const notifsBefore = await fetchJsonWithMeta(`${baseUrl}/api/v1/notifications`, {
    headers: rootSess.readHeaders,
  });
  const notifCountBefore = (notifsBefore.json?.notifications || []).length;

  await withAgentMcp(agentA.mcpTok, async (callMcp) => {
    const c2 = await callMcp("nookrel.agent.tasks.claim", {
      project_uid: projMain,
      task_uid: t2Uid,
      holder_id: `mcp-t2-${tag}`,
      lease_ttl_secs: 30,
    });
    const c2Rec = unwrapMcpData(c2);
    const t2Lease = String(c2Rec?.lease_token || "");
    const t2Gen = Number(c2Rec?.lease_generation ?? 0);
    if (t2Lease) allRawSecrets.add(t2Lease);
    assertCheck(
      checks,
      "t141_s3_mcp_claim_t2_ok",
      !c2.isError && Boolean(t2Lease) && t2Gen >= 1,
      `isError=${c2.isError} gen=${t2Gen}`,
    );

    const p2 = await callMcp("nookrel.agent.tasks.pause_approval", {
      project_uid: projMain,
      task_uid: t2Uid,
      lease_token: t2Lease,
      lease_generation: t2Gen,
      approval_uid: "apr_live_rej_1",
      summary: "Needs approval before write",
    });
    const p2Obj = unwrapMcpData(p2);
    assertCheck(
      checks,
      "t141_s3_mcp_pause_approval_t2_ok",
      !p2.isError && p2Obj?.execution_state === "waiting_approval",
      `isError=${p2.isError} exec=${p2Obj?.execution_state}`,
    );
  });

  const rejectT2 = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projMain)}/agent-dispatches/${encodeURIComponent(t2Uid)}/approval-outcome`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({
        approval_uid: "apr_live_rej_1",
        approved: false,
        reason: "policy denied",
      }),
    },
  );
  const rejectT2Obj = rejectT2.json?.dispatch ?? rejectT2.json;
  assertCheck(
    checks,
    "t141_s3_reject_approval_sets_blocked",
    rejectT2.status === 200 &&
      rejectT2Obj?.execution_state === "blocked" &&
      rejectT2Obj?.task_status === "blocked",
    `status=${rejectT2.status} exec=${rejectT2Obj?.execution_state} task_status=${rejectT2Obj?.task_status}`,
  );

  const notifsAfter = await fetchJsonWithMeta(`${baseUrl}/api/v1/notifications`, {
    headers: rootSess.readHeaders,
  });
  const notifListAfter = notifsAfter.json?.notifications || [];
  const assignerNotified =
    notifListAfter.length > notifCountBefore ||
    notifListAfter.some((n) => String(n.resource_uid || "") === t2Uid || String(n.body || n.title || "").includes(t2Uid));
  assertCheck(
    checks,
    "t141_s3_reject_approval_notifies_assigner",
    notifsAfter.status === 200 && assignerNotified,
    `before=${notifCountBefore} after=${notifListAfter.length}`,
  );

  // =========================================================================
  // Scenario 4: Block / Missing Permission via MCP -> Blocked + Lease Released
  // =========================================================================
  const dT3 = await dispatchTask(projMain, agentA.uid, `T141 BlockMissingPerm ${tag}`, `t141-t3-${tag}`);
  const t3Uid = dT3.taskUid;
  assertCheck(
    checks,
    "t141_s4_dispatch_t3_201",
    (dT3.status === 201 || dT3.status === 200) && Boolean(t3Uid),
    `status=${dT3.status} task=${t3Uid}`,
  );

  await withAgentMcp(agentA.mcpTok, async (callMcp) => {
    const c3 = await callMcp("nookrel.agent.tasks.claim", {
      project_uid: projMain,
      task_uid: t3Uid,
      holder_id: `mcp-t3-${tag}`,
      lease_ttl_secs: 30,
    });
    const c3Rec = unwrapMcpData(c3);
    const t3Lease = String(c3Rec?.lease_token || "");
    const t3Gen = Number(c3Rec?.lease_generation ?? 0);
    if (t3Lease) allRawSecrets.add(t3Lease);
    assertCheck(
      checks,
      "t141_s4_mcp_claim_t3_ok",
      !c3.isError && Boolean(t3Lease),
      `isError=${c3.isError} gen=${t3Gen}`,
    );

    const b3 = await callMcp("nookrel.agent.tasks.block", {
      project_uid: projMain,
      task_uid: t3Uid,
      lease_token: t3Lease,
      lease_generation: t3Gen,
      kind: "missing_permission",
      reason: "need workbooks",
      next_step: "Grant workbooks permission",
      missing_permissions: ["workbooks"],
    });
    const b3Obj = unwrapMcpData(b3);
    assertCheck(
      checks,
      "t141_s4_mcp_block_sets_blocked_and_releases_lease",
      !b3.isError && b3Obj?.execution_state === "blocked" && b3Obj?.task_status === "blocked",
      `isError=${b3.isError} exec=${b3Obj?.execution_state} task_status=${b3Obj?.task_status}`,
    );

    const p3AfterBlock = await callMcp("nookrel.agent.tasks.progress", {
      project_uid: projMain,
      task_uid: t3Uid,
      lease_token: t3Lease,
      lease_generation: t3Gen,
      percent: 50,
      summary: "Must fail after block released lease",
    });
    assertCheck(
      checks,
      "t141_s4_old_lease_rejected_after_block",
      p3AfterBlock.isError === true,
      `isError=${p3AfterBlock.isError} code=${extractMcpErrorCode(p3AfterBlock)}`,
    );
  });

  // =========================================================================
  // Scenario 5: Reassign / Cancel / Archive / Revoke Immediate Cutoff
  // =========================================================================
  // T4: Reassign from agentA -> agentB cuts off agentA
  const dT4 = await dispatchTask(projMain, agentA.uid, `T141 Reassign ${tag}`, `t141-t4-${tag}`);
  const t4Uid = dT4.taskUid;
  const cT4 = await restCall(
    agentA.restTok,
    "POST",
    `/projects/${encodeURIComponent(projMain)}/tasks/${encodeURIComponent(t4Uid)}/claim`,
    { holder_id: `rest-t4-${tag}`, lease_ttl_secs: 30 },
  );
  const cT4Rec = cT4.json?.receipt ?? cT4.json;
  const t4Lease = String(cT4Rec?.lease_token || "");
  const t4Gen = Number(cT4Rec?.lease_generation ?? 0);
  if (t4Lease) allRawSecrets.add(t4Lease);

  const reassignT4 = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projMain)}/agent-dispatches/${encodeURIComponent(t4Uid)}/reassign`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({
        new_assignee_uid: agentB.uid,
        new_assignee_kind: "agent",
        reason: "Reassigned to agentB in T141",
      }),
    },
  );
  const reassignObj = reassignT4.json?.dispatch ?? reassignT4.json;
  const t4OldProg = await restCall(
    agentA.restTok,
    "POST",
    `/projects/${encodeURIComponent(projMain)}/tasks/${encodeURIComponent(t4Uid)}/progress`,
    {
      lease_token: t4Lease,
      lease_generation: t4Gen,
      percent: 30,
      summary: "Old agentA must be rejected after reassign",
    },
  );
  assertCheck(
    checks,
    "t141_s5_reassign_t4_cuts_off_old_agent_a",
    reassignT4.status === 200 &&
      reassignObj?.agent_uid === agentB.uid &&
      (t4OldProg.status === 403 || t4OldProg.status === 409),
    `reassign_status=${reassignT4.status} old_prog_status=${t4OldProg.status} code=${t4OldProg.json?.code}`,
  );

  // T5: Cancel cuts off agentA
  const dT5 = await dispatchTask(projMain, agentA.uid, `T141 Cancel ${tag}`, `t141-t5-${tag}`);
  const t5Uid = dT5.taskUid;
  const cT5 = await restCall(
    agentA.restTok,
    "POST",
    `/projects/${encodeURIComponent(projMain)}/tasks/${encodeURIComponent(t5Uid)}/claim`,
    { holder_id: `rest-t5-${tag}`, lease_ttl_secs: 30 },
  );
  const cT5Rec = cT5.json?.receipt ?? cT5.json;
  const t5Lease = String(cT5Rec?.lease_token || "");
  const t5Gen = Number(cT5Rec?.lease_generation ?? 0);
  if (t5Lease) allRawSecrets.add(t5Lease);

  const cancelT5 = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projMain)}/agent-dispatches/${encodeURIComponent(t5Uid)}/cancel`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({ reason: "Cancelled in T141" }),
    },
  );
  const cancelT5Obj = cancelT5.json?.dispatch ?? cancelT5.json;
  const t5OldProg = await restCall(
    agentA.restTok,
    "POST",
    `/projects/${encodeURIComponent(projMain)}/tasks/${encodeURIComponent(t5Uid)}/progress`,
    {
      lease_token: t5Lease,
      lease_generation: t5Gen,
      percent: 30,
      summary: "Cancelled task progress must fail",
    },
  );
  assertCheck(
    checks,
    "t141_s5_cancel_t5_cuts_off_executor",
    cancelT5.status === 200 &&
      cancelT5Obj?.execution_state === "cancelled" &&
      (t5OldProg.status === 403 || t5OldProg.status === 409),
    `cancel_status=${cancelT5.status} old_prog_status=${t5OldProg.status} code=${t5OldProg.json?.code}`,
  );

  // T6: Archive projArch cuts off agentA
  const dT6 = await dispatchTask(projArch, agentA.uid, `T141 Archive ${tag}`, `t141-t6-${tag}`);
  const t6Uid = dT6.taskUid;
  const cT6 = await restCall(
    agentA.restTok,
    "POST",
    `/projects/${encodeURIComponent(projArch)}/tasks/${encodeURIComponent(t6Uid)}/claim`,
    { holder_id: `rest-t6-${tag}`, lease_ttl_secs: 30 },
  );
  const cT6Rec = cT6.json?.receipt ?? cT6.json;
  const t6Lease = String(cT6Rec?.lease_token || "");
  const t6Gen = Number(cT6Rec?.lease_generation ?? 0);
  if (t6Lease) allRawSecrets.add(t6Lease);

  const archRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projArch)}/archive`,
    {
      method: "POST",
      headers: rootSess.csrfOnlyHeaders,
    },
  );
  const t6OldProg = await restCall(
    agentA.restTok,
    "POST",
    `/projects/${encodeURIComponent(projArch)}/tasks/${encodeURIComponent(t6Uid)}/progress`,
    {
      lease_token: t6Lease,
      lease_generation: t6Gen,
      percent: 30,
      summary: "Archived project progress must fail",
    },
  );
  assertCheck(
    checks,
    "t141_s5_archive_proj_cuts_off_executor",
    archRes.status === 200 &&
      (t6OldProg.status === 403 || t6OldProg.status === 404 || t6OldProg.status === 409),
    `archive_status=${archRes.status} old_prog_status=${t6OldProg.status} code=${t6OldProg.json?.code}`,
  );

  // T7: Emergency revoke agentB cuts off agentB MCP progress immediately
  const dT7 = await dispatchTask(projMain, agentB.uid, `T141 Revoke ${tag}`, `t141-t7-${tag}`);
  const t7Uid = dT7.taskUid;
  let t7Lease = "";
  let t7Gen = 0;
  await withAgentMcp(agentB.mcpTok, async (callMcp) => {
    const c7 = await callMcp("nookrel.agent.tasks.claim", {
      project_uid: projMain,
      task_uid: t7Uid,
      holder_id: `mcp-t7-${tag}`,
      lease_ttl_secs: 30,
    });
    const c7Rec = unwrapMcpData(c7);
    t7Lease = String(c7Rec?.lease_token || "");
    t7Gen = Number(c7Rec?.lease_generation ?? 0);
    if (t7Lease) allRawSecrets.add(t7Lease);
    assertCheck(
      checks,
      "t141_s5_agent_b_claims_t7_mcp_ok",
      !c7.isError && Boolean(t7Lease),
      `isError=${c7.isError} gen=${t7Gen}`,
    );
  });

  const revokeB = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/agents/${encodeURIComponent(agentB.uid)}/emergency-revoke`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({}),
    },
  );
  assertCheck(
    checks,
    "t141_s5_emergency_revoke_agent_b_200",
    revokeB.status === 200 && revokeB.json?.status === "revoked",
    `status=${revokeB.status}`,
  );

  let revokeBCutoffOk = false;
  let revokeBDetail = "";
  if (cfg.useSdk) {
    try {
      await withOfficialSdkClient(liveMcpUrl, agentB.mcpTok, async (client) => {
        const res = parseMcpToolResult(
          await client.callTool({
            name: "nookrel.agent.tasks.progress",
            arguments: {
              project_uid: projMain,
              task_uid: t7Uid,
              lease_token: t7Lease,
              lease_generation: t7Gen,
              percent: 50,
              summary: "Revoked agentB must fail",
            },
          }),
        );
        revokeBCutoffOk = res.isError === true;
        revokeBDetail = `sdk isError=${res.isError}`;
      });
    } catch {
      revokeBCutoffOk = true;
      revokeBDetail = "sdk_rejected_401";
    }
  } else {
    const probeB = new NookrelMcpClient({ baseUrl: liveMcpUrl, token: agentB.mcpTok, locale: "en" });
    const resB = await probeB.callTool("nookrel.agent.tasks.progress", {
      project_uid: projMain,
      task_uid: t7Uid,
      lease_token: t7Lease,
      lease_generation: t7Gen,
      percent: 50,
      summary: "Revoked agentB must fail",
    });
    revokeBCutoffOk =
      resB.status === 401 || resB.status === 403 || resB.json?.result?.isError === true;
    revokeBDetail = `native status=${resB.status} code=${resB.json?.code}`;
  }
  assertCheck(
    checks,
    "t141_s5_revoked_agent_b_progress_rejected",
    revokeBCutoffOk,
    revokeBDetail,
  );

  const summary = {
    ok: true,
    base_url: baseUrl,
    projects: { main: projMain, archive: projArch },
    agents: { agent_a: agentA.uid, agent_b: agentB.uid },
    use_sdk: Boolean(cfg.useSdk),
    mcp_transport: mcpTransportLabel,
    tasks: {
      t1_progress_and_approval: t1Uid,
      t2_rejected_approval: t2Uid,
      t3_blocked_missing_perm: t3Uid,
      t4_reassigned: t4Uid,
      t5_cancelled: t5Uid,
      t6_archived_project: t6Uid,
      t7_revoked_agent: t7Uid,
    },
    secrets_redacted: {
      agent_a_rest: redactSecret(agentA.restTok),
      agent_a_mcp: redactSecret(agentA.mcpTok),
      agent_b_rest: redactSecret(agentB.restTok),
      agent_b_mcp: redactSecret(agentB.mcpTok),
      t1_lease_initial: redactSecret(t1Lease1),
      t1_lease_resumed: redactSecret(t1Lease2),
    },
    total_checks: checks.length + 1,
    checks,
  };

  assertOutputSecretsRedacted(summary, allRawSecrets);
  assertCheck(
    checks,
    "t141_output_secrets_and_lease_tokens_redacted_clean",
    true,
    `verified_zero_raw_secrets=${allRawSecrets.size}`,
  );
  summary.total_checks = checks.length;
  assertOutputSecretsRedacted(summary, allRawSecrets);

  return summary;
}

export const T142_SEVEN_GROUP_PARITY = [
  {
    group: "projects_search",
    restPaths: ["/api/v1/ext/projects", "/api/v1/ext/search"],
    mcpTools: ["nookrel.projects.list", "nookrel.search.query"],
  },
  {
    group: "tasks_comments_delivery",
    restPaths: [
      "/api/v1/ext/projects/{project_uid}/tasks",
      "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/comments",
      "/api/v1/ext/agent/tasks/poll",
      "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/claim",
      "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/progress",
      "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/deliver",
      "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/deliveries",
    ],
    mcpTools: [
      "nookrel.tasks.list",
      "nookrel.tasks.comments.list",
      "nookrel.agent.tasks.poll",
      "nookrel.agent.tasks.claim",
      "nookrel.agent.tasks.progress",
      "nookrel.agent.tasks.deliver",
      "nookrel.agent.tasks.deliveries.list",
    ],
  },
  {
    group: "docs",
    restPaths: [
      "/api/v1/ext/projects/{project_uid}/docs",
      "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/local-edit",
    ],
    mcpTools: ["nookrel.docs.list", "nookrel.docs.local_edit"],
  },
  {
    group: "tables",
    restPaths: [
      "/api/v1/ext/projects/{project_uid}/tables",
      "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/query",
    ],
    mcpTools: ["nookrel.tables.list", "nookrel.tables.records.query"],
  },
  {
    group: "workbooks",
    restPaths: [
      "/api/v1/ext/projects/{project_uid}/workbooks",
      "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/export",
    ],
    mcpTools: ["nookrel.workbooks.list", "nookrel.workbooks.export"],
  },
  {
    group: "files",
    restPaths: [
      "/api/v1/ext/projects/{project_uid}/files",
      "/api/v1/ext/projects/{project_uid}/files/{file_uid}/download",
    ],
    mcpTools: ["nookrel.files.list", "nookrel.files.download"],
  },
  {
    group: "execution_recovery",
    restPaths: [
      "/api/v1/ext/projects/{project_uid}/ai/change-plans",
      "/api/v1/ext/projects/{project_uid}/ai/approvals/{approval_uid}",
      "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}",
      "/api/v1/ext/projects/{project_uid}/resources/{kind}/{uid}/versions",
    ],
    mcpTools: [
      "nookrel.plans.create",
      "nookrel.approvals.get",
      "nookrel.runs.get",
      "nookrel.resources.versions",
    ],
  },
];

/**
 * Runs the full T142 live Agent Task Delivery, Server Readback Verification, Pending Review,
 * Human Return & Resubmit, Downgraded Assigner Takeover via `/api/v1/mine`, Authorized Auto-Complete,
 * and PRD §11.2 7-Group REST + MCP Parity verification suite.
 *
 * Compatible with `--use-sdk` (official `@modelcontextprotocol/sdk` Client + StreamableHTTPClientTransport).
 * Strictly redacts all raw tokens and lease tokens from output JSON.
 */
export async function verifyT142(cfg) {
  const baseUrl = String(cfg.baseUrl || "http://127.0.0.1:18080").replace(/\/+$/, "");
  const origin = new URL(baseUrl).origin;
  const tag = crypto.randomUUID().slice(0, 6);
  const checks = [];
  const allRawSecrets = new Set();

  const initToken = cfg.initToken || process.env.NK_INIT_TOKEN || process.env.NOOKREL_INIT_TOKEN || "";
  const adminUsername = cfg.username || "root_admin";
  const adminPassword = cfg.password || `T142Admin!${crypto.randomBytes(6).toString("hex")}`;
  const memberPassword = `T142Member!${crypto.randomBytes(6).toString("hex")}`;
  const leaseTtlSecs = Number(cfg.leaseTtlSecs ?? 2);
  const leaseWaitMs = Number(cfg.leaseWaitMs ?? 2300);
  if (initToken) allRawSecrets.add(initToken);
  allRawSecrets.add(adminPassword);
  allRawSecrets.add(memberPassword);

  // 0. Bootstrap / login as root_admin
  const status0 = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/status`);
  assertCheck(
    checks,
    "t142_auth_status_200",
    status0.status === 200 && typeof status0.json?.initialized === "boolean",
    `status=${status0.status} initialized=${status0.json?.initialized}`,
  );

  if (status0.json?.initialized === false) {
    if (!initToken) {
      throw new Error(
        "Server is uninitialized; provide --init-token (or NK_INIT_TOKEN / NOOKREL_INIT_TOKEN) to bootstrap",
      );
    }
    const setupRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/setup`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: origin },
      body: JSON.stringify({
        init_token: initToken,
        team_name: `Nookrel T142 Team ${tag}`,
        admin_username: adminUsername,
        admin_password: adminPassword,
        visitor_locale: "en",
      }),
    });
    if (setupRes.json?.recovery_credential_once) {
      allRawSecrets.add(String(setupRes.json.recovery_credential_once));
    }
    assertCheck(
      checks,
      "t142_bootstrap_setup_201",
      setupRes.status === 201 && Boolean(setupRes.json?.admin_user_uid),
      `status=${setupRes.status} admin_uid=${setupRes.json?.admin_user_uid || ""}`,
    );
  }

  async function humanLogin(identifier, password) {
    const loginRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/login`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: origin },
      body: JSON.stringify({ identifier, password, visitor_locale: "en" }),
    });
    const cookie = extractCookieHeader(loginRes.setCookies);
    let csrf = loginRes.json?.csrf_token || "";
    let userUid = loginRes.json?.user?.user_uid || "";
    if (cookie && (!csrf || !userUid)) {
      const st = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/status`, {
        headers: { Cookie: cookie },
      });
      csrf = csrf || st.json?.csrf_token || "";
      userUid = userUid || st.json?.user?.user_uid || "";
    }
    return {
      status: loginRes.status,
      cookie,
      csrf,
      userUid,
      readHeaders: { Cookie: cookie, "X-Nookrel-Locale": "en" },
      writeHeaders: {
        "Content-Type": "application/json",
        Origin: origin,
        Cookie: cookie,
        "X-CSRF-Token": csrf,
        "X-Nookrel-Locale": "en",
      },
    };
  }

  const rootSess = await humanLogin(adminUsername, adminPassword);
  assertCheck(
    checks,
    "t142_root_admin_login_200",
    rootSess.status === 200 && Boolean(rootSess.cookie && rootSess.csrf && rootSess.userUid),
    `status=${rootSess.status} user_uid=${rootSess.userUid}`,
  );

  // Create editor_assigner and proj_admin
  const assignerUsername = `editor_assigner_${tag}`;
  const padminUsername = `proj_admin_${tag}`;

  const createAssigner = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/admin/users`, {
    method: "POST",
    headers: rootSess.writeHeaders,
    body: JSON.stringify({
      username: assignerUsername,
      password: memberPassword,
      team_role: "member",
      locale: "en",
    }),
  });
  const assignerUid = createAssigner.json?.user_uid || "";
  assertCheck(
    checks,
    "t142_create_editor_assigner_201",
    createAssigner.status === 201 && Boolean(assignerUid),
    `status=${createAssigner.status} uid=${assignerUid}`,
  );

  const createPadmin = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/admin/users`, {
    method: "POST",
    headers: rootSess.writeHeaders,
    body: JSON.stringify({
      username: padminUsername,
      password: memberPassword,
      team_role: "member",
      locale: "en",
    }),
  });
  const padminUid = createPadmin.json?.user_uid || "";
  assertCheck(
    checks,
    "t142_create_proj_admin_201",
    createPadmin.status === 201 && Boolean(padminUid),
    `status=${createPadmin.status} uid=${padminUid}`,
  );

  // Create project + assign members
  const projRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/projects`, {
    method: "POST",
    headers: rootSess.writeHeaders,
    body: JSON.stringify({
      name: `T142 Delivery Review ${tag}`,
      description: "T142 live delivery verification, review takeover, auto-complete & 7-group parity",
    }),
  });
  const projectUid = projRes.json?.project?.project_uid || projRes.json?.project_uid || "";
  assertCheck(
    checks,
    "t142_create_project_201",
    (projRes.status === 201 || projRes.status === 200) && Boolean(projectUid),
    `status=${projRes.status} project=${projectUid}`,
  );

  const addAssigner = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/members`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({
        subject_uid: assignerUid,
        subject_kind: "human",
        role: "editor",
        granted_actions: "read,write",
      }),
    },
  );
  const addPadmin = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/members`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({
        subject_uid: padminUid,
        subject_kind: "human",
        role: "project_admin",
        granted_actions: "read,write,manage",
      }),
    },
  );
  assertCheck(
    checks,
    "t142_assign_project_roles_200",
    addAssigner.status === 200 && addPadmin.status === 200,
    `assigner=${addAssigner.status} padmin=${addPadmin.status}`,
  );

  const assignerSess = await humanLogin(assignerUsername, memberPassword);
  const padminSess = await humanLogin(padminUsername, memberPassword);
  assertCheck(
    checks,
    "t142_human_reviewers_login_200",
    assignerSess.status === 200 && padminSess.status === 200,
    `assigner=${assignerSess.status} padmin=${padminSess.status}`,
  );

  // Create real document doc1 in the project
  const doc1Title = `T142 Committed Deliverable ${tag}`;
  const doc1Res = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/docs`,
    {
      method: "POST",
      headers: assignerSess.writeHeaders,
      body: JSON.stringify({
        title: doc1Title,
        blocks: [],
      }),
    },
  );
  const doc1Uid = doc1Res.json?.document?.doc_uid || doc1Res.json?.doc_uid || "";
  assertCheck(
    checks,
    "t142_create_real_doc1_201",
    (doc1Res.status === 201 || doc1Res.status === 200) && Boolean(doc1Uid),
    `status=${doc1Res.status} doc=${doc1Uid}`,
  );

  // Create Agent agent_dev with full 7-group categories + REST + MCP
  const agentWizard = await fetchJsonWithMeta(`${baseUrl}/api/v1/agents/wizard`, {
    method: "POST",
    headers: rootSess.writeHeaders,
    body: JSON.stringify({
      display_name: `agent_dev_${tag}`,
      responsibility: "T142 delivery verification and 7-group REST/MCP parity agent",
      owner_user_uid: rootSess.userUid,
      avatar_color: "#059669",
      avatar_initials: "AD",
      locale: "en",
      project_grants: [
        {
          project_uid: projectUid,
          role: "editor",
          granted_actions: [
            "tasks",
            "docs",
            "tables",
            "table_schema",
            "table_records",
            "workbooks",
            "files",
            "file_upload",
            "file_download",
            "execution",
          ],
          allow_export: true,
          allow_delete_own: false,
        },
      ],
      web_login_enabled: false,
      rest_enabled: true,
      mcp_enabled: true,
      approval_policy: "preview",
      quota_rpm: 180,
      quota_daily_calls: 10000,
      can_create_project: false,
    }),
  });
  const agentUid = agentWizard.json?.agent?.agent_uid || "";
  const agentGuide = agentWizard.json?.connection_guide || agentWizard.json?.agent?.connection_guide || {};
  const issuedToks = Array.isArray(agentWizard.json?.issued_tokens_once)
    ? agentWizard.json.issued_tokens_once
    : [];
  const restTok = issuedToks.find((t) => t.channel === "rest")?.raw_token_once || "";
  const mcpTok = issuedToks.find((t) => t.channel === "mcp")?.raw_token_once || "";
  if (restTok) allRawSecrets.add(restTok);
  if (mcpTok) allRawSecrets.add(mcpTok);
  assertCheck(
    checks,
    "t142_create_agent_dev_201",
    (agentWizard.status === 201 || agentWizard.status === 200) &&
      Boolean(agentUid) &&
      restTok.startsWith("nka_rest_") &&
      mcpTok.startsWith("nka_mcp_"),
    `status=${agentWizard.status} agent=${agentUid} rest=${redactSecret(restTok)} mcp=${redactSecret(mcpTok)}`,
  );

  const liveRestBaseUrl = resolveGuideUrl(agentGuide.rest_base_url, origin, "/api/v1/ext");
  const liveMcpUrl = resolveGuideUrl(agentGuide.mcp_url, origin, "/mcp");

  async function restCall(method, subPath, bodyObj = undefined) {
    return fetchJsonWithMeta(`${liveRestBaseUrl}${subPath}`, {
      method,
      headers: {
        Authorization: `Bearer ${restTok}`,
        "X-Nookrel-Locale": "en",
        ...(bodyObj !== undefined ? { "Content-Type": "application/json" } : {}),
      },
      ...(bodyObj !== undefined ? { body: JSON.stringify(bodyObj) } : {}),
    });
  }

  async function withDevMcp(fn) {
    if (cfg.useSdk) {
      return withOfficialSdkClient(liveMcpUrl, mcpTok, async (client) => {
        const listTools = async () => (await client.listTools())?.tools || [];
        const call = async (name, args) =>
          parseMcpToolResult(await client.callTool({ name, arguments: args }));
        return fn(call, listTools, "official-sdk");
      });
    }
    const mcp = new NookrelMcpClient({ baseUrl: liveMcpUrl, token: mcpTok, locale: "en" });
    const init = await mcp.initialize("2025-11-25");
    if (init.status !== 200 || !mcp.sessionId) {
      throw new Error(`T142 MCP initialize failed: status=${init.status}`);
    }
    await mcp.sendInitialized();
    try {
      const listTools = async () => (await mcp.listTools())?.json?.result?.tools || [];
      const call = async (name, args) => parseMcpToolResult(await mcp.callTool(name, args));
      return await fn(call, listTools, "native");
    } finally {
      await mcp.disconnect();
    }
  }

  async function dispatchTask(sess, title, dedupeKey, allowAutoComplete) {
    const res = await fetchJsonWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches`,
      {
        method: "POST",
        headers: sess.writeHeaders,
        body: JSON.stringify({
          agent_uid: agentUid,
          title,
          goal: `Deliver verified artifact for ${title}`,
          allowed_resources: [doc1Uid],
          required_categories: ["tasks", "docs"],
          delivery_requirements: "Verified document link and change summary",
          dedupe_key: dedupeKey,
          allow_auto_complete: allowAutoComplete,
        }),
      },
    );
    const obj = res.json?.dispatch ?? res.json;
    return { status: res.status, obj, taskUid: obj?.task_uid || "" };
  }

  // =========================================================================
  // Scenario 1: Old Lease Submit Rejected + Valid REST Submit -> Pending Review
  //             + Lease Released -> Post-TTL Poll Does NOT Re-Dispatch
  // =========================================================================
  const dT1 = await dispatchTask(assignerSess, `T142 Review Task ${tag}`, `t142-t1-${tag}`, false);
  const t1Uid = dT1.taskUid;
  assertCheck(
    checks,
    "t142_s1_assigner_dispatches_t1_201",
    (dT1.status === 201 || dT1.status === 200) &&
      Boolean(t1Uid) &&
      dT1.obj?.allow_auto_complete === false,
    `status=${dT1.status} task=${t1Uid}`,
  );

  // Claim #1 with short lease -> expire -> Claim #2
  const c1Res = await restCall(
    "POST",
    `/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(t1Uid)}/claim`,
    { holder_id: `rest-old-${tag}`, lease_ttl_secs: leaseTtlSecs },
  );
  const c1Rec = c1Res.json?.receipt ?? c1Res.json;
  const lease1 = String(c1Rec?.lease_token || "");
  const gen1 = Number(c1Rec?.lease_generation ?? 0);
  if (lease1) allRawSecrets.add(lease1);
  assertCheck(
    checks,
    "t142_s1_claim1_rest_ok",
    (c1Res.status === 200 || c1Res.status === 201) && gen1 === 1 && Boolean(lease1),
    `status=${c1Res.status} gen=${gen1}`,
  );

  await new Promise((r) => setTimeout(r, leaseWaitMs));

  const c2Res = await restCall(
    "POST",
    `/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(t1Uid)}/claim`,
    { holder_id: `rest-cur-${tag}`, lease_ttl_secs: leaseTtlSecs },
  );
  const c2Rec = c2Res.json?.receipt ?? c2Res.json;
  const lease2 = String(c2Rec?.lease_token || "");
  const gen2 = Number(c2Rec?.lease_generation ?? 0);
  if (lease2) allRawSecrets.add(lease2);
  assertCheck(
    checks,
    "t142_s1_reclaim2_after_expiry_ok",
    (c2Res.status === 200 || c2Res.status === 201) && gen2 >= 2 && Boolean(lease2) && lease2 !== lease1,
    `status=${c2Res.status} gen=${gen2}`,
  );

  // Old lease (lease1 / gen1) attempts deliver -> MUST be rejected 409 LEASE_EXPIRED_OR_STALE!
  const oldDeliver = await restCall(
    "POST",
    `/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(t1Uid)}/deliver`,
    {
      lease_token: lease1,
      lease_generation: gen1,
      deliverable_links: [{ resource_type: "doc", resource_uid: doc1Uid, label: doc1Title, version: 1 }],
      change_summary: "Stale lease submit must fail",
      self_check_passed: true,
    },
  );
  assertCheck(
    checks,
    "t142_s1_old_lease_deliver_rejected_409",
    oldDeliver.status === 409 && oldDeliver.json?.code === "LEASE_EXPIRED_OR_STALE",
    `status=${oldDeliver.status} code=${oldDeliver.json?.code}`,
  );

  // Current lease (lease2 / gen2) submits valid deliverable linking doc1 -> rev1 pending_review, task still in_progress!
  const del1Res = await restCall(
    "POST",
    `/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(t1Uid)}/deliver`,
    {
      lease_token: lease2,
      lease_generation: gen2,
      deliverable_links: [{ resource_type: "doc", resource_uid: doc1Uid, label: doc1Title, version: 1 }],
      change_summary: "Initial verified delivery rev1 linking doc1",
      self_check_passed: true,
    },
  );
  const del1 = del1Res.json?.delivery;
  const dispAfterDel1 = del1Res.json?.dispatch;
  const del1Uid = del1?.delivery_uid || "";
  assertCheck(
    checks,
    "t142_s1_valid_rest_deliver_rev1_pending_review_in_progress",
    del1Res.status === 200 &&
      Boolean(del1Uid) &&
      del1?.revision_no === 1 &&
      del1?.verification_passed === true &&
      del1?.status === "pending_review" &&
      dispAfterDel1?.execution_state === "pending_review" &&
      dispAfterDel1?.task_status === "in_progress" &&
      (dispAfterDel1?.lease_expires_at_ms === null || dispAfterDel1?.lease_expires_at_ms === undefined),
    `status=${del1Res.status} rev=${del1?.revision_no} verified=${del1?.verification_passed} del_status=${del1?.status} exec=${dispAfterDel1?.execution_state} task_status=${dispAfterDel1?.task_status}`,
  );

  // Sleep past original lease TTL -> poll via BOTH REST & MCP/SDK -> T1 MUST NOT be re-dispatched!
  await new Promise((r) => setTimeout(r, leaseWaitMs));

  const restPollPending = await restCall(
    "GET",
    `/agent/tasks/poll?${new URLSearchParams({ project_uid: projectUid, limit: "20" }).toString()}`,
  );
  const restShowsPendingT1 = (restPollPending.json?.items || []).some((it) => it.task_uid === t1Uid);
  assertCheck(
    checks,
    "t142_s1_rest_poll_does_not_redispatch_pending_review",
    restPollPending.status === 200 && !restShowsPendingT1,
    `status=${restPollPending.status} shows_t1=${restShowsPendingT1}`,
  );

  let mcpTransportLabel = cfg.useSdk ? "official-sdk" : "native";
  await withDevMcp(async (callMcp, _listTools, transportLabel) => {
    mcpTransportLabel = transportLabel;
    const mcpPollPending = await callMcp("nookrel.agent.tasks.poll", {
      project_uid: projectUid,
      limit: 20,
    });
    const mItems =
      mcpPollPending.payload?.data?.items ??
      (Array.isArray(mcpPollPending.payload?.data) ? mcpPollPending.payload.data : []);
    const mcpShowsPendingT1 = mItems.some((it) => it.task_uid === t1Uid);
    assertCheck(
      checks,
      "t142_s1_mcp_poll_does_not_redispatch_pending_review",
      !mcpPollPending.isError && !mcpShowsPendingT1,
      `transport=${transportLabel} shows_t1=${mcpShowsPendingT1}`,
    );
  });

  // =========================================================================
  // Scenario 2: Human Return -> Doc Intact -> MCP Re-Claim & Resubmit rev2 ->
  //             Downgraded Assigner 403 -> Project Admin Takeover via /mine -> Approve
  // =========================================================================
  const returnFeedback = "Please add cost breakdown";
  const ret1Res = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches/${encodeURIComponent(t1Uid)}/deliveries/${encodeURIComponent(del1Uid)}/return`,
    {
      method: "POST",
      headers: assignerSess.writeHeaders,
      body: JSON.stringify({ feedback: returnFeedback }),
    },
  );
  assertCheck(
    checks,
    "t142_s2_assigner_returns_rev1_keeps_in_progress",
    ret1Res.status === 200 &&
      ret1Res.json?.delivery?.status === "returned" &&
      ret1Res.json?.delivery?.review_feedback === returnFeedback &&
      ret1Res.json?.dispatch?.execution_state === "waiting_pickup" &&
      ret1Res.json?.dispatch?.task_status === "in_progress",
    `status=${ret1Res.status} del=${ret1Res.json?.delivery?.status} exec=${ret1Res.json?.dispatch?.execution_state} task=${ret1Res.json?.dispatch?.task_status}`,
  );

  // Verify doc1 is STILL intact & unmodified (return NEVER rolls back committed business writes!)
  const doc1Check = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/docs/${encodeURIComponent(doc1Uid)}`,
    { headers: assignerSess.readHeaders },
  );
  const doc1CheckObj = doc1Check.json?.document ?? doc1Check.json;
  assertCheck(
    checks,
    "t142_s2_committed_doc1_intact_after_return",
    doc1Check.status === 200 && doc1CheckObj?.doc_uid === doc1Uid && doc1CheckObj?.title === doc1Title,
    `status=${doc1Check.status} doc=${doc1CheckObj?.doc_uid}`,
  );

  // Agent re-claims T1 via MCP/Official SDK and submits rev2 via MCP!
  let del2Uid = "";
  let lease3 = "";
  let mcpDeliveries = [];
  await withDevMcp(async (callMcp) => {
    const c3 = await callMcp("nookrel.agent.tasks.claim", {
      project_uid: projectUid,
      task_uid: t1Uid,
      holder_id: `mcp-rev2-${tag}`,
      lease_ttl_secs: 30,
    });
    const c3Rec = c3.payload?.data?.receipt ?? c3.payload?.data ?? c3.payload;
    lease3 = String(c3Rec?.lease_token || "");
    const gen3 = Number(c3Rec?.lease_generation ?? 0);
    if (lease3) allRawSecrets.add(lease3);
    assertCheck(
      checks,
      "t142_s2_mcp_reclaims_t1_for_rev2_ok",
      !c3.isError && gen3 > gen2 && Boolean(lease3),
      `isError=${c3.isError} gen=${gen3}`,
    );

    const d2 = await callMcp("nookrel.agent.tasks.deliver", {
      project_uid: projectUid,
      task_uid: t1Uid,
      lease_token: lease3,
      lease_generation: gen3,
      deliverable_links: [{ resource_type: "doc", resource_uid: doc1Uid, label: doc1Title, version: 1 }],
      change_summary: "Added cost breakdown in rev2 via MCP",
      self_check_passed: true,
    });
    const d2Data = d2.payload?.data ?? d2.payload;
    const del2 = d2Data?.delivery;
    del2Uid = del2?.delivery_uid || "";
    assertCheck(
      checks,
      "t142_s2_mcp_submits_rev2_pending_review",
      !d2.isError &&
        Boolean(del2Uid) &&
        del2?.revision_no === 2 &&
        del2?.status === "pending_review" &&
        del2?.verification_passed === true,
      `isError=${d2.isError} rev=${del2?.revision_no} status=${del2?.status}`,
    );

    const listMcp = await callMcp("nookrel.agent.tasks.deliveries.list", {
      project_uid: projectUid,
      task_uid: t1Uid,
    });
    mcpDeliveries =
      listMcp.payload?.data?.items ??
      listMcp.payload?.data?.deliveries ??
      (Array.isArray(listMcp.payload?.data) ? listMcp.payload.data : []);
    assertCheck(
      checks,
      "t142_s2_mcp_deliveries_list_shows_rev1_and_rev2",
      !listMcp.isError &&
        mcpDeliveries.length === 2 &&
        mcpDeliveries.some(
          (r) => r.revision_no === 1 && r.status === "returned" && r.review_feedback === returnFeedback,
        ) &&
        mcpDeliveries.some((r) => r.revision_no === 2 && r.status === "pending_review"),
      `count=${mcpDeliveries.length}`,
    );
  });

  // REST deliveries list parity
  const listRest = await restCall(
    "GET",
    `/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(t1Uid)}/deliveries`,
  );
  const restDeliveries = listRest.json?.items ?? listRest.json?.deliveries ?? [];
  assertCheck(
    checks,
    "t142_s2_rest_deliveries_list_parity_rev1_and_rev2",
    listRest.status === 200 &&
      restDeliveries.length === 2 &&
      restDeliveries.some((r) => r.revision_no === 1 && r.status === "returned") &&
      restDeliveries.some((r) => r.revision_no === 2 && r.status === "pending_review"),
    `rest_count=${restDeliveries.length} mcp_count=${mcpDeliveries.length}`,
  );

  // Downgrade editor_assigner to viewer -> approve attempt MUST be rejected 403 REVIEWER_PERMISSION_REQUIRED!
  const downgradeRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/members`,
    {
      method: "POST",
      headers: rootSess.writeHeaders,
      body: JSON.stringify({
        subject_uid: assignerUid,
        subject_kind: "human",
        role: "viewer",
        granted_actions: "read",
      }),
    },
  );
  assertCheck(
    checks,
    "t142_s2_downgrade_assigner_to_viewer_200",
    downgradeRes.status === 200,
    `status=${downgradeRes.status}`,
  );

  const downgradedApprove = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches/${encodeURIComponent(t1Uid)}/deliveries/${encodeURIComponent(del2Uid)}/approve`,
    {
      method: "POST",
      headers: assignerSess.writeHeaders,
      body: JSON.stringify({ feedback: "Viewer must not approve" }),
    },
  );
  assertCheck(
    checks,
    "t142_s2_downgraded_assigner_approve_rejected_403",
    downgradedApprove.status === 403 &&
      downgradedApprove.json?.code === "REVIEWER_PERMISSION_REQUIRED",
    `status=${downgradedApprove.status} code=${downgradedApprove.json?.code}`,
  );

  // proj_admin calls GET /api/v1/mine -> sees rev2 with reviewer_takeover === true!
  const mineRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/mine`, {
    headers: padminSess.readHeaders,
  });
  const mineDeliveries = mineRes.json?.pending_agent_deliveries || [];
  const mineRev2 = mineDeliveries.find((d) => d.delivery_uid === del2Uid);
  assertCheck(
    checks,
    "t142_s2_proj_admin_mine_shows_rev2_with_reviewer_takeover",
    mineRes.status === 200 && Boolean(mineRev2) && mineRev2?.reviewer_takeover === true,
    `status=${mineRes.status} found=${Boolean(mineRev2)} takeover=${mineRev2?.reviewer_takeover}`,
  );

  // proj_admin approves rev2 -> completed + done!
  const approveRev2 = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches/${encodeURIComponent(t1Uid)}/deliveries/${encodeURIComponent(del2Uid)}/approve`,
    {
      method: "POST",
      headers: padminSess.writeHeaders,
      body: JSON.stringify({ feedback: "Approved via project_admin takeover" }),
    },
  );
  assertCheck(
    checks,
    "t142_s2_proj_admin_takeover_approves_rev2_completed_done",
    approveRev2.status === 200 &&
      approveRev2.json?.delivery?.status === "approved" &&
      approveRev2.json?.dispatch?.execution_state === "completed" &&
      approveRev2.json?.dispatch?.task_status === "done",
    `status=${approveRev2.status} del=${approveRev2.json?.delivery?.status} exec=${approveRev2.json?.dispatch?.execution_state} task=${approveRev2.json?.dispatch?.task_status}`,
  );

  // Verify project activity shows independent Agent identity & channel attribution
  const actRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/activity`,
    { headers: padminSess.readHeaders },
  );
  const acts = actRes.json?.activities ?? actRes.json?.items ?? [];
  const hasAgentRestOrMcpAct = acts.some(
    (a) =>
      (a.actor_uid === agentUid || a.actor_kind === "agent") &&
      (a.channel === "rest" || a.channel === "mcp"),
  );
  assertCheck(
    checks,
    "t142_s2_activity_attributes_independent_agent_and_channel",
    actRes.status === 200 && hasAgentRestOrMcpAct,
    `activities=${acts.length} attributed=${hasAgentRestOrMcpAct}`,
  );

  // =========================================================================
  // Scenario 3: Authorized Auto-Complete vs Unverified Non-Auto-Complete
  // =========================================================================
  // T2: allow_auto_complete=true, broken non-existent deliverable link -> verification_passed=false -> MUST NOT auto-complete!
  const dT2 = await dispatchTask(padminSess, `T142 Unverified AutoComplete ${tag}`, `t142-t2-${tag}`, true);
  const t2Uid = dT2.taskUid;
  const cT2 = await restCall(
    "POST",
    `/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(t2Uid)}/claim`,
    { holder_id: `rest-t2-${tag}`, lease_ttl_secs: 30 },
  );
  const cT2Rec = cT2.json?.receipt ?? cT2.json;
  const t2Lease = String(cT2Rec?.lease_token || "");
  const t2Gen = Number(cT2Rec?.lease_generation ?? 0);
  if (t2Lease) allRawSecrets.add(t2Lease);

  const delT2Res = await restCall(
    "POST",
    `/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(t2Uid)}/deliver`,
    {
      lease_token: t2Lease,
      lease_generation: t2Gen,
      deliverable_links: [
        { resource_type: "doc", resource_uid: "doc_nonexistent_999", label: "Broken link" },
      ],
      change_summary: "Submitting broken link to verify no auto-complete",
      self_check_passed: true,
    },
  );
  assertCheck(
    checks,
    "t142_s3_unverified_broken_link_does_not_auto_complete",
    delT2Res.status === 200 &&
      delT2Res.json?.delivery?.verification_passed === false &&
      delT2Res.json?.delivery?.status === "pending_review" &&
      delT2Res.json?.dispatch?.execution_state === "pending_review" &&
      delT2Res.json?.dispatch?.task_status === "in_progress",
    `status=${delT2Res.status} verified=${delT2Res.json?.delivery?.verification_passed} del=${delT2Res.json?.delivery?.status} exec=${delT2Res.json?.dispatch?.execution_state}`,
  );

  // T3: allow_auto_complete=true, valid link via MCP/Official SDK -> auto_completed + completed + done + report retained!
  const dT3 = await dispatchTask(padminSess, `T142 Verified AutoComplete ${tag}`, `t142-t3-${tag}`, true);
  const t3Uid = dT3.taskUid;
  await withDevMcp(async (callMcp) => {
    const cT3 = await callMcp("nookrel.agent.tasks.claim", {
      project_uid: projectUid,
      task_uid: t3Uid,
      holder_id: `mcp-t3-${tag}`,
      lease_ttl_secs: 30,
    });
    const cT3Rec = cT3.payload?.data?.receipt ?? cT3.payload?.data ?? cT3.payload;
    const t3Lease = String(cT3Rec?.lease_token || "");
    const t3Gen = Number(cT3Rec?.lease_generation ?? 0);
    if (t3Lease) allRawSecrets.add(t3Lease);

    const delT3 = await callMcp("nookrel.agent.tasks.deliver", {
      project_uid: projectUid,
      task_uid: t3Uid,
      lease_token: t3Lease,
      lease_generation: t3Gen,
      deliverable_links: [{ resource_type: "doc", resource_uid: doc1Uid, label: doc1Title, version: 1 }],
      change_summary: "Verified low-risk delivery for authorized auto-complete",
      self_check_passed: true,
    });
    const d3Data = delT3.payload?.data ?? delT3.payload;
    const del3 = d3Data?.delivery;
    const disp3 = d3Data?.dispatch;
    const hasReport = Boolean(
      del3?.verification_report_json || del3?.verification_report,
    );
    assertCheck(
      checks,
      "t142_s3_verified_mcp_deliver_auto_completes_with_report",
      !delT3.isError &&
        del3?.verification_passed === true &&
        del3?.status === "auto_completed" &&
        disp3?.execution_state === "completed" &&
        disp3?.task_status === "done" &&
        hasReport,
      `isError=${delT3.isError} verified=${del3?.verification_passed} del=${del3?.status} exec=${disp3?.execution_state} task=${disp3?.task_status}`,
    );
  });

  // =========================================================================
  // Scenario 4: PRD §11.2 7-Group REST OpenAPI + MCP tools/list Parity Check
  // =========================================================================
  const openApiRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/openapi.json`);
  const openApiPaths = new Set(Object.keys(openApiRes.json?.paths || {}));
  let mcpToolNames = new Set();
  await withDevMcp(async (_callMcp, listTools) => {
    const tools = await listTools();
    mcpToolNames = new Set(tools.map((t) => t.name));
  });

  const missingRestByGroup = [];
  const missingMcpByGroup = [];
  for (const grp of T142_SEVEN_GROUP_PARITY) {
    for (const rp of grp.restPaths) {
      if (!openApiPaths.has(rp)) missingRestByGroup.push(`${grp.group}:${rp}`);
    }
    for (const mt of grp.mcpTools) {
      if (!mcpToolNames.has(mt)) missingMcpByGroup.push(`${grp.group}:${mt}`);
    }
  }
  assertCheck(
    checks,
    "t142_s4_prd_11_2_seven_group_rest_openapi_and_mcp_parity",
    openApiRes.status === 200 &&
      missingRestByGroup.length === 0 &&
      missingMcpByGroup.length === 0,
    `openapi_paths=${openApiPaths.size} mcp_tools=${mcpToolNames.size} missing_rest=[${missingRestByGroup.join(",")}] missing_mcp=[${missingMcpByGroup.join(",")}]`,
  );

  // Build strictly redacted summary & self-audit ZERO raw secrets or lease_tokens leaked
  const summary = {
    ok: true,
    base_url: baseUrl,
    project_uid: projectUid,
    agent_uid: agentUid,
    doc1_uid: doc1Uid,
    use_sdk: Boolean(cfg.useSdk),
    mcp_transport: mcpTransportLabel,
    tasks: {
      t1_review_return_takeover: t1Uid,
      t2_unverified_no_autocomplete: t2Uid,
      t3_verified_autocomplete: t3Uid,
    },
    deliveries: {
      t1_rev1_returned: del1Uid,
      t1_rev2_approved: del2Uid,
    },
    seven_group_parity: {
      groups_verified: T142_SEVEN_GROUP_PARITY.length,
      openapi_paths_count: openApiPaths.size,
      mcp_tools_count: mcpToolNames.size,
    },
    secrets_redacted: {
      agent_rest_token: redactSecret(restTok),
      agent_mcp_token: redactSecret(mcpTok),
      t1_lease1: redactSecret(lease1),
      t1_lease2: redactSecret(lease2),
      t1_lease3: redactSecret(lease3),
    },
    total_checks: checks.length + 1,
    checks,
  };

  assertOutputSecretsRedacted(summary, allRawSecrets);
  assertCheck(
    checks,
    "t142_output_secrets_and_lease_tokens_redacted_clean",
    true,
    `verified_zero_raw_secrets=${allRawSecrets.size}`,
  );
  summary.total_checks = checks.length;
  assertOutputSecretsRedacted(summary, allRawSecrets);

  return summary;
}

export const WEBHOOK_REPLAY_WINDOW_SECS = 300;

/**
 * Computes Nookrel HMAC-SHA256 webhook signature header:
 * `sha256=<hex(HMAC-SHA256(secret, "{timestamp}.{event_id}.{body}"))>`
 */
export function signWebhookPayload(secret, timestampSecs, eventId, rawBody) {
  const mac = crypto
    .createHmac("sha256", String(secret))
    .update(`${timestampSecs}.${eventId}.${rawBody}`)
    .digest("hex");
  return `sha256=${mac}`;
}

/**
 * Constant-time verification of Nookrel webhook signature and ±300s replay window.
 */
export function verifyWebhookSignature(
  secret,
  timestampSecs,
  eventId,
  rawBody,
  signatureHeader,
  nowSecs = Math.floor(Date.now() / 1000),
) {
  const ts = Number(timestampSecs);
  if (!Number.isFinite(ts) || Math.abs(nowSecs - ts) > WEBHOOK_REPLAY_WINDOW_SECS) {
    return { ok: false, reason: "WEBHOOK_TIMESTAMP_EXPIRED" };
  }
  const provided = String(signatureHeader || "").trim();
  const expected = signWebhookPayload(secret, ts, eventId, rawBody);
  const a = Buffer.from(provided, "utf8");
  const b = Buffer.from(expected, "utf8");
  if (a.length !== b.length || !crypto.timingSafeEqual(a, b)) {
    return { ok: false, reason: "WEBHOOK_SIGNATURE_INVALID" };
  }
  return { ok: true, reason: "ok" };
}

function startIsolatedWebhookReceiver(listenHost = "127.0.0.1", advertiseHost = "127.0.0.1") {
  const FETCH_BAD_PORTS = new Set([
    1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668,
    6669, 6697, 10080,
  ]);
  const okReceived = [];
  const flakyHits = [];
  const timeoutHits = [];
  const redirectHits = [];
  const pendingTimers = new Set();

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", `http://${advertiseHost}`);
    let rawBody = "";
    req.on("data", (chunk) => {
      rawBody += chunk;
    });
    req.on("end", () => {
      const eventId = String(req.headers["x-nookrel-event-id"] || "");
      const timestamp = String(req.headers["x-nookrel-timestamp"] || "");
      const signature = String(req.headers["x-nookrel-signature"] || "");
      let json = null;
      try {
        json = rawBody.trim() ? JSON.parse(rawBody) : null;
      } catch {
        json = null;
      }

      if (url.pathname === "/ok") {
        okReceived.push({
          eventId,
          timestamp,
          signature,
          rawBody,
          json,
          receivedAtMs: Date.now(),
        });
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ ok: true }));
        return;
      }

      if (url.pathname === "/flaky") {
        flakyHits.push({ eventId, timestamp, signature, attempt: flakyHits.length + 1 });
        if (flakyHits.length === 1) {
          res.writeHead(500, { "Content-Type": "application/json" });
          res.end(JSON.stringify({ error: "simulated_first_attempt_500" }));
          return;
        }
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ ok: true, attempt: flakyHits.length }));
        return;
      }

      if (url.pathname === "/timeout") {
        timeoutHits.push({ eventId, timestamp });
        const timer = setTimeout(() => {
          pendingTimers.delete(timer);
          if (!res.writableEnded) {
            res.writeHead(200, { "Content-Type": "application/json" });
            res.end(JSON.stringify({ ok: true, delayed: true }));
          }
        }, 1500);
        timer.unref?.();
        pendingTimers.add(timer);
        return;
      }

      if (url.pathname === "/redirect-metadata") {
        redirectHits.push({ eventId, timestamp });
        res.writeHead(302, { Location: "http://169.254.169.254/latest/meta-data/" });
        res.end();
        return;
      }

      res.writeHead(404, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ error: "not_found" }));
    });
  });

  return new Promise((resolve, reject) => {
    const tryListen = () => {
      server.once("error", reject);
      server.listen(0, listenHost, () => {
        server.removeListener("error", reject);
        const addr = server.address();
        if (FETCH_BAD_PORTS.has(addr.port)) {
          server.close(() => tryListen());
          return;
        }
        const close = () =>
          new Promise((r) => {
            for (const t of pendingTimers) clearTimeout(t);
            pendingTimers.clear();
            server.closeAllConnections?.();
            server.close(() => r());
          });
        resolve({
          server,
          port: addr.port,
          baseUrl: `http://${advertiseHost}:${addr.port}`,
          okReceived,
          flakyHits,
          timeoutHits,
          redirectHits,
          close,
        });
      });
    };
    tryListen();
  });
}

/**
 * Runs the full T143 live Webhook Outbound/Inbound verification suite (EC-19 loopback receiver +
 * EC-16 REST + EC-17 official `@modelcontextprotocol/sdk` MCP Client):
 * - Target SSRF & private-IP policy validation (169.254.169.254 rejected, unapproved loopback rejected)
 * - Signed `agent_dispatch.created` outbound webhook with zero raw business body -> invalid sig does NOT claim ->
 *   valid HMAC-SHA256 triggers real official SDK MCP `nookrel.agent.tasks.claim`
 * - Redirect-to-metadata blocked, timeout failure recorded, flaky 500 -> manual resend -> delivered
 * - Authorized inbound receiver: invalid sig (401), expired timestamp (401), valid (201, deduplicated=false),
 *   replay same event_id (200, deduplicated=true), registered ONCE, ZERO direct business writes!
 * - Strictly redacts ALL tokens, signing secrets (`whsec_*`), lease tokens (`nkl_*`), and sentinels!
 */
export async function verifyT143(cfg) {
  const baseUrl = String(cfg.baseUrl || "http://127.0.0.1:18080").replace(/\/+$/, "");
  const origin = new URL(baseUrl).origin;
  const tag = crypto.randomUUID().slice(0, 6);
  const checks = [];
  const allRawSecrets = new Set();

  const initToken = cfg.initToken || process.env.NK_INIT_TOKEN || process.env.NOOKREL_INIT_TOKEN || "";
  const adminUsername = cfg.username || "root_admin";
  const adminPassword = cfg.password || `T143Admin!${crypto.randomBytes(6).toString("hex")}`;
  const listenHost = cfg.webhookListenHost || process.env.NK_WEBHOOK_LISTEN_HOST || "127.0.0.1";
  const advertiseHost = cfg.webhookAdvertiseHost || process.env.NK_WEBHOOK_ADVERTISE_HOST || "127.0.0.1";
  const bodySentinel = "SECRET_DOC_BODY_DO_NOT_LEAK_T143";
  if (initToken) allRawSecrets.add(initToken);
  allRawSecrets.add(adminPassword);
  allRawSecrets.add(bodySentinel);

  const receiver = await startIsolatedWebhookReceiver(listenHost, advertiseHost);
  try {
    // 0. Bootstrap / login as root_admin
    const status0 = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/status`);
    assertCheck(
      checks,
      "t143_auth_status_200",
      status0.status === 200 && typeof status0.json?.initialized === "boolean",
      `status=${status0.status} initialized=${status0.json?.initialized}`,
    );

    if (status0.json?.initialized === false) {
      if (!initToken) {
        throw new Error(
          "Server is uninitialized; provide --init-token (or NK_INIT_TOKEN / NOOKREL_INIT_TOKEN) to bootstrap",
        );
      }
      const setupRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/setup`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Origin: origin },
        body: JSON.stringify({
          init_token: initToken,
          team_name: `Nookrel T143 Team ${tag}`,
          admin_username: adminUsername,
          admin_password: adminPassword,
          visitor_locale: "en",
        }),
      });
      if (setupRes.json?.recovery_credential_once) {
        allRawSecrets.add(String(setupRes.json.recovery_credential_once));
      }
      assertCheck(
        checks,
        "t143_bootstrap_setup_201",
        setupRes.status === 201 && Boolean(setupRes.json?.admin_user_uid),
        `status=${setupRes.status} admin_uid=${setupRes.json?.admin_user_uid || ""}`,
      );
    }

    const loginRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/login`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: origin },
      body: JSON.stringify({ identifier: adminUsername, password: adminPassword, visitor_locale: "en" }),
    });
    const cookie = extractCookieHeader(loginRes.setCookies);
    let csrf = loginRes.json?.csrf_token || "";
    let rootUid = loginRes.json?.user?.user_uid || "";
    if (cookie && (!csrf || !rootUid)) {
      const st = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/status`, {
        headers: { Cookie: cookie },
      });
      csrf = csrf || st.json?.csrf_token || "";
      rootUid = rootUid || st.json?.user?.user_uid || "";
    }
    const readHeaders = { Cookie: cookie, "X-Nookrel-Locale": "en" };
    const writeHeaders = {
      "Content-Type": "application/json",
      Origin: origin,
      Cookie: cookie,
      "X-CSRF-Token": csrf,
      "X-Nookrel-Locale": "en",
    };
    assertCheck(
      checks,
      "t143_root_admin_login_200",
      loginRes.status === 200 && Boolean(cookie && csrf && rootUid),
      `status=${loginRes.status} uid=${rootUid}`,
    );

    // Create project with secret sentinel in description & create Agent with tasks + REST + MCP
    const projRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/projects`, {
      method: "POST",
      headers: writeHeaders,
      body: JSON.stringify({
        name: `T143 Webhooks ${tag}`,
        description: `Confidential project body ${bodySentinel}`,
      }),
    });
    const projectUid = projRes.json?.project?.project_uid || projRes.json?.project_uid || "";
    assertCheck(
      checks,
      "t143_create_project_201",
      (projRes.status === 201 || projRes.status === 200) && Boolean(projectUid),
      `status=${projRes.status} project=${projectUid}`,
    );

    const agentRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/agents/wizard`, {
      method: "POST",
      headers: writeHeaders,
      body: JSON.stringify({
        display_name: `agent_wh_${tag}`,
        responsibility: "T143 webhook-triggered claim worker",
        owner_user_uid: rootUid,
        avatar_color: "#7c3aed",
        avatar_initials: "WH",
        locale: "en",
        project_grants: [
          {
            project_uid: projectUid,
            role: "editor",
            granted_actions: ["tasks", "docs"],
            allow_export: false,
            allow_delete_own: false,
          },
        ],
        web_login_enabled: false,
        rest_enabled: true,
        mcp_enabled: true,
        approval_policy: "preview",
        quota_rpm: 120,
        quota_daily_calls: 10000,
        can_create_project: false,
      }),
    });
    const agentUid = agentRes.json?.agent?.agent_uid || "";
    const agentGuide = agentRes.json?.connection_guide || agentRes.json?.agent?.connection_guide || {};
    const issued = Array.isArray(agentRes.json?.issued_tokens_once) ? agentRes.json.issued_tokens_once : [];
    const restTok = issued.find((t) => t.channel === "rest")?.raw_token_once || "";
    const mcpTok = issued.find((t) => t.channel === "mcp")?.raw_token_once || "";
    if (restTok) allRawSecrets.add(restTok);
    if (mcpTok) allRawSecrets.add(mcpTok);
    assertCheck(
      checks,
      "t143_create_agent_201",
      (agentRes.status === 201 || agentRes.status === 200) &&
        Boolean(agentUid) &&
        restTok.startsWith("nka_rest_") &&
        mcpTok.startsWith("nka_mcp_"),
      `status=${agentRes.status} agent=${agentUid} rest=${redactSecret(restTok)} mcp=${redactSecret(mcpTok)}`,
    );

    const liveRestBaseUrl = resolveGuideUrl(agentGuide.rest_base_url, origin, "/api/v1/ext");
    const liveMcpUrl = resolveGuideUrl(agentGuide.mcp_url, origin, "/mcp");

    // 1. Target SSRF & Private-IP Validation
    const metaSub = await fetchJsonWithMeta(`${baseUrl}/api/v1/webhooks`, {
      method: "POST",
      headers: writeHeaders,
      body: JSON.stringify({
        name: `Blocked Metadata ${tag}`,
        target_url: "http://169.254.169.254/latest/meta-data/",
        project_uid: projectUid,
        allow_approved_private: true,
        subscribed_events: ["agent_dispatch.created"],
        timeout_ms: 2000,
        max_retries: 1,
      }),
    });
    assertCheck(
      checks,
      "t143_reject_metadata_ssrf_target",
      metaSub.status === 400 || metaSub.status === 403 || metaSub.status === 422,
      `status=${metaSub.status} code=${metaSub.json?.code}`,
    );

    const unapprovedPrivSub = await fetchJsonWithMeta(`${baseUrl}/api/v1/webhooks`, {
      method: "POST",
      headers: writeHeaders,
      body: JSON.stringify({
        name: `Blocked Loopback ${tag}`,
        target_url: `${receiver.baseUrl}/ok`,
        project_uid: projectUid,
        allow_approved_private: false,
        subscribed_events: ["agent_dispatch.created"],
        timeout_ms: 2000,
        max_retries: 1,
      }),
    });
    assertCheck(
      checks,
      "t143_reject_unapproved_private_loopback_target",
      unapprovedPrivSub.status === 400 || unapprovedPrivSub.status === 403 || unapprovedPrivSub.status === 422,
      `status=${unapprovedPrivSub.status} code=${unapprovedPrivSub.json?.code}`,
    );

    // 2. Signed Dispatch Notification -> Zero Raw Body -> Valid Sig Triggers Real Agent Claim
    const okSubRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/webhooks`, {
      method: "POST",
      headers: writeHeaders,
      body: JSON.stringify({
        name: `Approved OK Receiver ${tag}`,
        target_url: `${receiver.baseUrl}/ok`,
        project_uid: projectUid,
        allow_approved_private: true,
        subscribed_events: ["agent_dispatch.created"],
        timeout_ms: 3000,
        max_retries: 2,
      }),
    });
    const okWhObj = okSubRes.json?.webhook ?? okSubRes.json;
    const okWhUid = okWhObj?.webhook_uid || "";
    const okWhSecret = okSubRes.json?.signing_secret_once || okWhObj?.signing_secret_once || "";
    if (okWhSecret) allRawSecrets.add(okWhSecret);
    assertCheck(
      checks,
      "t143_create_ok_webhook_onetime_secret_201",
      (okSubRes.status === 201 || okSubRes.status === 200) &&
        Boolean(okWhUid) &&
        okWhSecret.startsWith("whsec_"),
      `status=${okSubRes.status} uid=${okWhUid} secret=${redactSecret(okWhSecret)}`,
    );

    // Re-read GET /api/v1/webhooks -> ZERO raw secret echoed!
    const listWhRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/webhooks`, { headers: readHeaders });
    assertCheck(
      checks,
      "t143_reread_webhooks_zero_plaintext_secret",
      listWhRes.status === 200 &&
        !listWhRes.text.includes(okWhSecret) &&
        !listWhRes.text.includes("signing_secret_once"),
      `status=${listWhRes.status} leaked=${listWhRes.text.includes(okWhSecret)}`,
    );

    // Dispatch a task with sentinel in goal -> triggers signed agent_dispatch.created webhook!
    const dispRes = await fetchJsonWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches`,
      {
        method: "POST",
        headers: writeHeaders,
        body: JSON.stringify({
          agent_uid: agentUid,
          title: `T143 Webhook Triggered Task ${tag}`,
          goal: `Process confidential payload ${bodySentinel}`,
          allowed_resources: ["srv-01"],
          required_categories: ["tasks"],
          delivery_requirements: "None",
          dedupe_key: `t143-wh-${tag}`,
        }),
      },
    );
    const dispObj = dispRes.json?.dispatch ?? dispRes.json;
    const taskUid = dispObj?.task_uid || "";
    assertCheck(
      checks,
      "t143_dispatch_task_201",
      (dispRes.status === 201 || dispRes.status === 200) && Boolean(taskUid),
      `status=${dispRes.status} task=${taskUid}`,
    );

    // Wait up to 3s for signed agent_dispatch.created notification to arrive at /ok receiver
    let matchedEvent = null;
    const deadline = Date.now() + 3000;
    while (Date.now() < deadline) {
      matchedEvent = receiver.okReceived.find(
        (ev) => ev.json?.resource_uid === taskUid || ev.json?.event_type === "agent_dispatch.created",
      );
      if (matchedEvent) break;
      await new Promise((r) => setTimeout(r, 50));
    }
    const validSigCheck = matchedEvent
      ? verifyWebhookSignature(
          okWhSecret,
          matchedEvent.timestamp,
          matchedEvent.eventId,
          matchedEvent.rawBody,
          matchedEvent.signature,
        )
      : { ok: false, reason: "no_event_received" };
    const tamperedSigCheck = matchedEvent
      ? verifyWebhookSignature(
          okWhSecret,
          matchedEvent.timestamp,
          matchedEvent.eventId,
          matchedEvent.rawBody,
          `sha256=${"0".repeat(64)}`,
        )
      : { ok: true, reason: "skipped" };
    const bodyContainsSentinel = matchedEvent ? matchedEvent.rawBody.includes(bodySentinel) : true;
    assertCheck(
      checks,
      "t143_outbound_dispatch_webhook_signed_and_summary_only",
      Boolean(matchedEvent) &&
        validSigCheck.ok === true &&
        tamperedSigCheck.ok === false &&
        Boolean(matchedEvent?.eventId) &&
        matchedEvent?.json?.resource_uid === taskUid &&
        !bodyContainsSentinel,
      `received=${Boolean(matchedEvent)} sig_ok=${validSigCheck.ok} tampered_rejected=${!tamperedSigCheck.ok} resource_uid=${matchedEvent?.json?.resource_uid} leaked_sentinel=${bodyContainsSentinel}`,
    );

    // Invalid-signature guard: tampered notification MUST NOT trigger claim; valid signature triggers MCP/SDK claim!
    let claimTriggeredOnTampered = false;
    if (tamperedSigCheck.ok) {
      claimTriggeredOnTampered = true;
    }
    let claimedOk = false;
    let claimedState = "";
    let claimedLeaseTok = "";
    let mcpTransportLabel = cfg.useSdk ? "official-sdk" : "native";
    if (validSigCheck.ok && matchedEvent?.json?.resource_uid) {
      const targetTaskUid = String(matchedEvent.json.resource_uid);
      if (cfg.useSdk) {
        await withOfficialSdkClient(liveMcpUrl, mcpTok, async (client) => {
          const c = parseMcpToolResult(
            await client.callTool({
              name: "nookrel.agent.tasks.claim",
              arguments: {
                project_uid: projectUid,
                task_uid: targetTaskUid,
                holder_id: `wh-sdk-runner-${tag}`,
                lease_ttl_secs: 30,
              },
            }),
          );
          const rec = c.payload?.data?.receipt ?? c.payload?.data ?? c.payload;
          claimedOk = !c.isError;
          claimedState = String(rec?.execution_state || "");
          claimedLeaseTok = String(rec?.lease_token || "");
        });
      } else {
        const mcp = new NookrelMcpClient({ baseUrl: liveMcpUrl, token: mcpTok, locale: "en" });
        await mcp.initialize("2025-11-25");
        await mcp.sendInitialized();
        try {
          const c = parseMcpToolResult(
            await mcp.callTool("nookrel.agent.tasks.claim", {
              project_uid: projectUid,
              task_uid: targetTaskUid,
              holder_id: `wh-native-runner-${tag}`,
              lease_ttl_secs: 30,
            }),
          );
          const rec = c.payload?.data?.receipt ?? c.payload?.data ?? c.payload;
          claimedOk = !c.isError;
          claimedState = String(rec?.execution_state || "");
          claimedLeaseTok = String(rec?.lease_token || "");
        } finally {
          await mcp.disconnect();
        }
      }
      if (claimedLeaseTok) allRawSecrets.add(claimedLeaseTok);
    }
    assertCheck(
      checks,
      "t143_valid_signed_webhook_triggers_mcp_claim_tampered_ignored",
      !claimTriggeredOnTampered && claimedOk && claimedState === "claimed" && Boolean(claimedLeaseTok),
      `transport=${mcpTransportLabel} claimed=${claimedOk} state=${claimedState} lease=${redactSecret(claimedLeaseTok)}`,
    );

    // Helper to extract delivery object from test-dispatch or deliveries list
    async function extractDeliveryForWebhook(testDispatchRes, whUid) {
      const direct = testDispatchRes.json?.delivery ?? (testDispatchRes.json?.delivery_uid ? testDispatchRes.json : null);
      if (direct && direct.delivery_uid) return direct;
      const listRes = await fetchJsonWithMeta(
        `${baseUrl}/api/v1/webhooks/deliveries?webhook_uid=${encodeURIComponent(whUid)}`,
        { headers: readHeaders },
      );
      const list = listRes.json?.deliveries ?? listRes.json?.items ?? [];
      return list.find((d) => d.webhook_uid === whUid) || list[0] || null;
    }

    // 3. Redirect-to-Metadata Blocked
    const redirSubRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/webhooks`, {
      method: "POST",
      headers: writeHeaders,
      body: JSON.stringify({
        name: `Redirect Metadata Test ${tag}`,
        target_url: `${receiver.baseUrl}/redirect-metadata`,
        project_uid: projectUid,
        allow_approved_private: true,
        subscribed_events: ["agent_dispatch.created"],
        timeout_ms: 2000,
        max_retries: 1,
      }),
    });
    const redirWhUid = (redirSubRes.json?.webhook ?? redirSubRes.json)?.webhook_uid || "";
    const redirSec = redirSubRes.json?.signing_secret_once || "";
    if (redirSec) allRawSecrets.add(redirSec);
    const redirDispatch = await fetchJsonWithMeta(
      `${baseUrl}/api/v1/webhooks/${encodeURIComponent(redirWhUid)}/test-dispatch`,
      { method: "POST", headers: writeHeaders, body: JSON.stringify({}) },
    );
    const redirDel = await extractDeliveryForWebhook(redirDispatch, redirWhUid);
    assertCheck(
      checks,
      "t143_redirect_to_metadata_blocked_not_delivered",
      Boolean(redirWhUid) &&
        Boolean(redirDel) &&
        redirDel.status !== "delivered" &&
        (redirDel.status === "failed" || redirDel.status === "dead_letter"),
      `status=${redirDel?.status} err=${redirDel?.last_error}`,
    );

    // 4. Timeout Recorded as Failed / Dead-Letter
    const toSubRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/webhooks`, {
      method: "POST",
      headers: writeHeaders,
      body: JSON.stringify({
        name: `Timeout Test ${tag}`,
        target_url: `${receiver.baseUrl}/timeout`,
        project_uid: projectUid,
        allow_approved_private: true,
        subscribed_events: ["agent_dispatch.created"],
        timeout_ms: 400,
        max_retries: 1,
      }),
    });
    const toWhUid = (toSubRes.json?.webhook ?? toSubRes.json)?.webhook_uid || "";
    const toSec = toSubRes.json?.signing_secret_once || "";
    if (toSec) allRawSecrets.add(toSec);
    const toDispatch = await fetchJsonWithMeta(
      `${baseUrl}/api/v1/webhooks/${encodeURIComponent(toWhUid)}/test-dispatch`,
      { method: "POST", headers: writeHeaders, body: JSON.stringify({}) },
    );
    const toDel = await extractDeliveryForWebhook(toDispatch, toWhUid);
    assertCheck(
      checks,
      "t143_timeout_delivery_marked_failed_or_dead_letter",
      Boolean(toWhUid) &&
        Boolean(toDel) &&
        (toDel.status === "dead_letter" || toDel.status === "failed"),
      `status=${toDel?.status} attempts=${toDel?.attempt_count} err=${toDel?.last_error}`,
    );

    // 5. Flaky 500 -> Failed/Dead-Letter -> Manual Resend -> Delivered!
    const flakySubRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/webhooks`, {
      method: "POST",
      headers: writeHeaders,
      body: JSON.stringify({
        name: `Flaky Resend Test ${tag}`,
        target_url: `${receiver.baseUrl}/flaky`,
        project_uid: projectUid,
        allow_approved_private: true,
        subscribed_events: ["agent_dispatch.created"],
        timeout_ms: 2000,
        max_retries: 1,
      }),
    });
    const flakyWhUid = (flakySubRes.json?.webhook ?? flakySubRes.json)?.webhook_uid || "";
    const flakySec = flakySubRes.json?.signing_secret_once || "";
    if (flakySec) allRawSecrets.add(flakySec);
    const flakyDispatch = await fetchJsonWithMeta(
      `${baseUrl}/api/v1/webhooks/${encodeURIComponent(flakyWhUid)}/test-dispatch`,
      { method: "POST", headers: writeHeaders, body: JSON.stringify({}) },
    );
    const flakyDel1 = await extractDeliveryForWebhook(flakyDispatch, flakyWhUid);
    const flakyDelUid = flakyDel1?.delivery_uid || "";
    assertCheck(
      checks,
      "t143_flaky_first_attempt_fails_500",
      Boolean(flakyDelUid) &&
        (flakyDel1?.status === "dead_letter" || flakyDel1?.status === "failed"),
      `delivery=${flakyDelUid} status=${flakyDel1?.status} http=${flakyDel1?.last_http_status}`,
    );

    const resendRes = await fetchJsonWithMeta(
      `${baseUrl}/api/v1/webhooks/deliveries/${encodeURIComponent(flakyDelUid)}/resend`,
      { method: "POST", headers: writeHeaders, body: JSON.stringify({}) },
    );
    const flakyDel2 = resendRes.json?.delivery ?? resendRes.json;
    assertCheck(
      checks,
      "t143_manual_resend_recovers_to_delivered",
      resendRes.status === 200 &&
        flakyDel2?.status === "delivered" &&
        Number(flakyDel2?.attempt_count ?? 0) >= 2,
      `status=${resendRes.status} del_status=${flakyDel2?.status} attempts=${flakyDel2?.attempt_count}`,
    );

    // 6. Authorized Inbound Event Receiver (Invalid Sig, Expired Timestamp, Valid, Dedup Replay, Zero Business Writes)
    const inboundCreate = await fetchJsonWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/inbound-webhooks`,
      {
        method: "POST",
        headers: writeHeaders,
        body: JSON.stringify({
          name: `T143 Inbound Source ${tag}`,
          allowed_event_types: ["*"],
        }),
      },
    );
    const srcObj = inboundCreate.json?.source ?? inboundCreate.json;
    const sourceUid = srcObj?.source_uid || "";
    const inboundSecret = inboundCreate.json?.signing_secret_once || srcObj?.signing_secret_once || "";
    if (inboundSecret) allRawSecrets.add(inboundSecret);
    assertCheck(
      checks,
      "t143_create_inbound_source_onetime_secret_201",
      (inboundCreate.status === 201 || inboundCreate.status === 200) &&
        Boolean(sourceUid) &&
        inboundSecret.startsWith("whsec_"),
      `status=${inboundCreate.status} source=${sourceUid} secret=${redactSecret(inboundSecret)}`,
    );

    // Record project task count BEFORE inbound events
    const tasksBeforeRes = await fetchJsonWithMeta(
      `${liveRestBaseUrl}/projects/${encodeURIComponent(projectUid)}/tasks?limit=100`,
      { headers: { Authorization: `Bearer ${restTok}`, "X-Nookrel-Locale": "en" } },
    );
    const taskCountBefore = (tasksBeforeRes.json?.items || []).length;

    const inboundUrl = `${baseUrl}/api/v1/webhooks/inbound/${encodeURIComponent(sourceUid)}`;
    const inboundBody = JSON.stringify({
      event_type: "external.alert",
      summary: "T143 external alert",
      data: { host: "srv-01" },
    });
    const nowSecs = Math.floor(Date.now() / 1000);

    // 6a. Invalid HMAC signature -> 401
    const badSigRes = await fetchJsonWithMeta(inboundUrl, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-Nookrel-Event-Id": `ext_evt_badsig_${tag}`,
        "X-Nookrel-Timestamp": String(nowSecs),
        "X-Nookrel-Signature": `sha256=${"a".repeat(64)}`,
      },
      body: inboundBody,
    });
    assertCheck(
      checks,
      "t143_inbound_invalid_signature_rejected_401",
      badSigRes.status === 401,
      `status=${badSigRes.status} code=${badSigRes.json?.code}`,
    );

    // 6b. Expired timestamp (now - 600s) with valid HMAC -> 401
    const oldTs = nowSecs - 600;
    const oldEvtId = `ext_evt_expired_${tag}`;
    const expiredSig = signWebhookPayload(inboundSecret, oldTs, oldEvtId, inboundBody);
    const expiredRes = await fetchJsonWithMeta(inboundUrl, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-Nookrel-Event-Id": oldEvtId,
        "X-Nookrel-Timestamp": String(oldTs),
        "X-Nookrel-Signature": expiredSig,
      },
      body: inboundBody,
    });
    assertCheck(
      checks,
      "t143_inbound_expired_timestamp_rejected_401",
      expiredRes.status === 401,
      `status=${expiredRes.status} code=${expiredRes.json?.code}`,
    );

    // 6c. Valid signed inbound event -> 201, deduplicated === false
    const validEvtId = "ext_evt_t143_001";
    const validSig = signWebhookPayload(inboundSecret, nowSecs, validEvtId, inboundBody);
    const validInRes = await fetchJsonWithMeta(inboundUrl, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-Nookrel-Event-Id": validEvtId,
        "X-Nookrel-Timestamp": String(nowSecs),
        "X-Nookrel-Signature": validSig,
      },
      body: inboundBody,
    });
    assertCheck(
      checks,
      "t143_inbound_valid_signed_event_201_not_dedup",
      (validInRes.status === 201 || validInRes.status === 200) &&
        validInRes.json?.accepted === true &&
        validInRes.json?.deduplicated === false,
      `status=${validInRes.status} accepted=${validInRes.json?.accepted} dedup=${validInRes.json?.deduplicated}`,
    );

    // 6d. Replay EXACT SAME event_id -> 200, deduplicated === true
    const replayInRes = await fetchJsonWithMeta(inboundUrl, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-Nookrel-Event-Id": validEvtId,
        "X-Nookrel-Timestamp": String(nowSecs),
        "X-Nookrel-Signature": validSig,
      },
      body: inboundBody,
    });
    assertCheck(
      checks,
      "t143_inbound_duplicate_event_id_deduplicated_200",
      replayInRes.status === 200 &&
        replayInRes.json?.accepted === true &&
        replayInRes.json?.deduplicated === true,
      `status=${replayInRes.status} accepted=${replayInRes.json?.accepted} dedup=${replayInRes.json?.deduplicated}`,
    );

    // 6e. List inbound events -> registered EXACTLY ONCE + zero plaintext secret + task count UNCHANGED!
    const inboundListRes = await fetchJsonWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/inbound-webhooks`,
      { headers: readHeaders },
    );
    const inboundEvents = inboundListRes.json?.events ?? inboundListRes.json?.inbound_events ?? [];
    const matchingEvents = inboundEvents.filter((e) => e.external_event_id === validEvtId);
    const tasksAfterRes = await fetchJsonWithMeta(
      `${liveRestBaseUrl}/projects/${encodeURIComponent(projectUid)}/tasks?limit=100`,
      { headers: { Authorization: `Bearer ${restTok}`, "X-Nookrel-Locale": "en" } },
    );
    const taskCountAfter = (tasksAfterRes.json?.items || []).length;
    assertCheck(
      checks,
      "t143_inbound_event_registered_once_zero_business_writes",
      inboundListRes.status === 200 &&
        matchingEvents.length === 1 &&
        !inboundListRes.text.includes(inboundSecret) &&
        taskCountAfter === taskCountBefore,
      `matching_events=${matchingEvents.length} tasks_before=${taskCountBefore} tasks_after=${taskCountAfter}`,
    );

    const summary = {
      ok: true,
      base_url: baseUrl,
      project_uid: projectUid,
      agent_uid: agentUid,
      task_uid: taskUid,
      use_sdk: Boolean(cfg.useSdk),
      mcp_transport: mcpTransportLabel,
      webhook_receiver_base_url: receiver.baseUrl,
      webhooks: {
        ok_uid: okWhUid,
        redirect_uid: redirWhUid,
        timeout_uid: toWhUid,
        flaky_uid: flakyWhUid,
        flaky_delivery_uid: flakyDelUid,
        inbound_source_uid: sourceUid,
      },
      secrets_redacted: {
        agent_rest_token: redactSecret(restTok),
        agent_mcp_token: redactSecret(mcpTok),
        ok_webhook_secret: redactSecret(okWhSecret),
        inbound_source_secret: redactSecret(inboundSecret),
        claimed_lease_token: redactSecret(claimedLeaseTok),
      },
      total_checks: checks.length + 1,
      checks,
    };

    assertOutputSecretsRedacted(summary, allRawSecrets);
    assertCheck(
      checks,
      "t143_output_secrets_and_signing_keys_redacted_clean",
      true,
      `verified_zero_raw_secrets=${allRawSecrets.size}`,
    );
    summary.total_checks = checks.length;
    assertOutputSecretsRedacted(summary, allRawSecrets);

    return summary;
  } finally {
    await receiver.close();
  }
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

export function parseCliArgs(argv) {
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
    verifyT139: false,
    verifyT140: false,
    verifyT141: false,
    verifyT142: false,
    verifyT143: false,
    webhookListenHost: process.env.NK_WEBHOOK_LISTEN_HOST || "127.0.0.1",
    webhookAdvertiseHost: process.env.NK_WEBHOOK_ADVERTISE_HOST || "127.0.0.1",
    initToken: process.env.NK_INIT_TOKEN || process.env.NOOKREL_INIT_TOKEN || "",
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
    else if (a === "--verify-t139") args.verifyT139 = true;
    else if (a === "--verify-t140") args.verifyT140 = true;
    else if (a === "--verify-t141") args.verifyT141 = true;
    else if (a === "--verify-t142") args.verifyT142 = true;
    else if (a === "--verify-t143") args.verifyT143 = true;
    else if (a === "--webhook-listen-host" && argv[i + 1]) args.webhookListenHost = argv[++i];
    else if (a === "--webhook-advertise-host" && argv[i + 1]) args.webhookAdvertiseHost = argv[++i];
    else if (a === "--init-token" && argv[i + 1]) args.initToken = argv[++i];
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
  --verify-t139           Run T139 live Agent Mgmt, API Overview, Token Lifecycle & Member Policy suite
  --verify-t140           Run T140 live Agent Task Dispatch, Poll, Claim Race, Renew & Reclaim suite
  --verify-t141           Run T141 live Agent Lifecycle (Progress, Sanitization, Approval Pause, Block, Reassign/Cancel/Archive/Revoke) suite
  --verify-t142           Run T142 live Agent Delivery, Readback Verification, Return/Takeover, Auto-Complete & 7-Group Parity suite
  --verify-t143           Run T143 live Signed Outbound/Inbound Webhooks, SSRF/Redirect, Retry/Resend & Claim suite (EC-19)
  --webhook-listen-host <ip> Loopback/bind IP for T143 embedded Webhook receiver (default: 127.0.0.1)
  --webhook-advertise-host <host> Hostname/IP advertised to Nookrel server for T143 receiver (default: 127.0.0.1)
  --init-token <tok>      Optional bootstrap init token for uninitialized T139–T143 server ($NK_INIT_TOKEN)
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

  if (args.verifyT143) {
    const res = await verifyT143({
      baseUrl: args.baseUrl,
      initToken: args.initToken || undefined,
      username: args.username || undefined,
      password: args.password || undefined,
      webhookListenHost: args.webhookListenHost,
      webhookAdvertiseHost: args.webhookAdvertiseHost,
      useSdk: args.useSdk,
    });
    console.log(JSON.stringify(res, null, 2));
    return;
  }

  if (args.verifyT142) {
    const res = await verifyT142({
      baseUrl: args.baseUrl,
      initToken: args.initToken || undefined,
      username: args.username || undefined,
      password: args.password || undefined,
      useSdk: args.useSdk,
    });
    console.log(JSON.stringify(res, null, 2));
    return;
  }

  if (args.verifyT141) {
    const res = await verifyT141({
      baseUrl: args.baseUrl,
      initToken: args.initToken || undefined,
      username: args.username || undefined,
      password: args.password || undefined,
      useSdk: args.useSdk,
    });
    console.log(JSON.stringify(res, null, 2));
    return;
  }

  if (args.verifyT140) {
    const res = await verifyT140({
      baseUrl: args.baseUrl,
      initToken: args.initToken || undefined,
      username: args.username || undefined,
      password: args.password || undefined,
      useSdk: args.useSdk,
    });
    console.log(JSON.stringify(res, null, 2));
    return;
  }

  if (args.verifyT139) {
    const res = await verifyT139({
      baseUrl: args.baseUrl,
      initToken: args.initToken || undefined,
      username: args.username || undefined,
      password: args.password || undefined,
      useSdk: args.useSdk,
    });
    console.log(JSON.stringify(res, null, 2));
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

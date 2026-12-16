import { describe, expect, it } from "vitest";
import {
  buildAuthorizeContextUrl,
  buildAuthorizeDecisionPayload,
  formatExpiryMinutes,
  isWriteScope,
  parseOAuthAuthorizeSearch,
  pickLocalizedRisks,
  pickLocalizedScopeLabel,
  registrationKindI18nKey,
  validateAuthorizeParams,
  type OAuthAuthorizeContext,
} from "./oauthConsentHelpers";

describe("oauthConsentHelpers (T136)", () => {
  const sampleSearch =
    "?client_id=cli_123&redirect_uri=http%3A%2F%2F127.0.0.1%3A9999%2Fcb&response_type=code&scope=mcp%3Aread+mcp%3Awrite&state=st_abc&code_challenge=chal_xyz&code_challenge_method=S256&resource=http%3A%2F%2F127.0.0.1%3A18080%2Fmcp";

  it("parses query parameters and builds backend context URL accurately", () => {
    const parsed = parseOAuthAuthorizeSearch(sampleSearch);
    expect(parsed.client_id).toBe("cli_123");
    expect(parsed.redirect_uri).toBe("http://127.0.0.1:9999/cb");
    expect(parsed.response_type).toBe("code");
    expect(parsed.scope).toBe("mcp:read mcp:write");
    expect(parsed.state).toBe("st_abc");
    expect(parsed.code_challenge).toBe("chal_xyz");
    expect(parsed.code_challenge_method).toBe("S256");
    expect(parsed.resource).toBe("http://127.0.0.1:18080/mcp");

    expect(validateAuthorizeParams(parsed)).toBeNull();

    const url = buildAuthorizeContextUrl(parsed);
    expect(url.startsWith("/api/v1/oauth/authorize/context?")).toBe(true);
    const reparsed = new URLSearchParams(url.split("?")[1] ?? "");
    expect(reparsed.get("client_id")).toBe("cli_123");
    expect(reparsed.get("code_challenge_method")).toBe("S256");
    expect(reparsed.get("resource")).toBe("http://127.0.0.1:18080/mcp");
  });

  it("validates required OAuth 2.1 + PKCE S256 parameters", () => {
    const valid = parseOAuthAuthorizeSearch(sampleSearch);
    expect(validateAuthorizeParams({ ...valid, client_id: "" })).toBe(
      "oauth.consent.err_missing_client",
    );
    expect(validateAuthorizeParams({ ...valid, redirect_uri: "" })).toBe(
      "oauth.consent.err_missing_redirect",
    );
    expect(validateAuthorizeParams({ ...valid, response_type: "token" })).toBe(
      "oauth.consent.err_invalid_response_type",
    );
    expect(validateAuthorizeParams({ ...valid, code_challenge_method: "plain" })).toBe(
      "oauth.consent.err_missing_pkce",
    );
  });

  it("builds approve and deny decision payloads without undefined optional keys", () => {
    const parsed = parseOAuthAuthorizeSearch(sampleSearch);
    const approvePayload = buildAuthorizeDecisionPayload(parsed, ["prj_1", "prj_2"], "approve");
    expect(approvePayload.decision).toBe("approve");
    expect(approvePayload.project_uids).toEqual(["prj_1", "prj_2"]);
    expect(approvePayload.code_challenge).toBe("chal_xyz");

    const denyPayload = buildAuthorizeDecisionPayload(
      { ...parsed, scope: "", state: "", resource: "" },
      ["prj_1"],
      "deny",
    );
    expect(denyPayload.decision).toBe("deny");
    expect("project_uids" in denyPayload).toBe(false);
    expect("scope" in denyPayload).toBe(false);
    expect("state" in denyPayload).toBe(false);
    expect("resource" in denyPayload).toBe(false);
  });

  it("selects localized scope labels, risk notices, write-scope flags, and expiry minutes", () => {
    const readScope = {
      scope: "mcp:read",
      access_level: "read",
      label_zh: "只读项目与工具",
      label_en: "Read projects and tools",
    };
    const writeScope = {
      scope: "mcp:write",
      access_level: "write",
      label_zh: "写入与变更草案",
      label_en: "Write and submit change plans",
    };
    expect(isWriteScope(readScope)).toBe(false);
    expect(isWriteScope(writeScope)).toBe(true);
    expect(pickLocalizedScopeLabel(readScope, "zh-CN")).toBe("只读项目与工具");
    expect(pickLocalizedScopeLabel(readScope, "en")).toBe("Read projects and tools");

    const ctx: OAuthAuthorizeContext = {
      client_id: "cli_1",
      client_name: "CLI",
      registration_kind: "dynamic",
      redirect_uri: "http://127.0.0.1/cb",
      resource_audience: "http://127.0.0.1/mcp",
      state: "s1",
      agent_uid: "agt_1",
      agent_display_name: "Bot",
      identity_mode: "user_delegated",
      requested_scopes: [readScope, writeScope],
      available_projects: [],
      expires_in_secs: 900,
      risk_notices_zh: ["中文风险提示"],
      risk_notices_en: ["English risk notice"],
    };
    expect(pickLocalizedRisks(ctx, "zh-CN")).toEqual(["中文风险提示"]);
    expect(pickLocalizedRisks(ctx, "en")).toEqual(["English risk notice"]);
    expect(formatExpiryMinutes(900)).toBe(15);
    expect(formatExpiryMinutes(30)).toBe(1);
    expect(registrationKindI18nKey("cimd")).toBe("oauth.consent.reg_cimd");
    expect(registrationKindI18nKey("pre_registered")).toBe("oauth.consent.reg_pre_registered");
    expect(registrationKindI18nKey("dynamic")).toBe("oauth.consent.reg_dynamic");
    expect(registrationKindI18nKey("other")).toBe("oauth.consent.reg_unknown");
  });
});

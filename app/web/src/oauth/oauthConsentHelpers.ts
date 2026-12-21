import type { Locale } from "../i18n/index";

export interface OAuthAuthorizeQueryParams {
  client_id: string;
  redirect_uri: string;
  response_type: string;
  scope: string;
  state: string;
  code_challenge: string;
  code_challenge_method: string;
  resource: string;
}

export interface OAuthScopeDescriptor {
  scope: string;
  access_level: "read" | "write" | string;
  label_zh: string;
  label_en: string;
}

export interface OAuthProjectOption {
  project_uid: string;
  project_name: string;
  user_role: string;
  agent_role: string;
}

export interface OAuthAuthorizeContext {
  client_id: string;
  client_name: string;
  registration_kind: string;
  redirect_uri: string;
  resource_audience: string;
  state: string | null;
  agent_uid: string;
  agent_display_name: string;
  identity_mode: string;
  requested_scopes: OAuthScopeDescriptor[];
  available_projects: OAuthProjectOption[];
  expires_in_secs: number;
  risk_notices_zh: string[];
  risk_notices_en: string[];
}

export interface OAuthAuthorizeContextResponse {
  context: OAuthAuthorizeContext;
}

export interface OAuthAuthorizeDecisionPayload {
  client_id: string;
  redirect_uri: string;
  response_type: string;
  scope?: string;
  state?: string;
  code_challenge: string;
  code_challenge_method: string;
  resource?: string;
  project_uids?: string[];
  decision: "approve" | "deny";
}

export interface OAuthAuthorizeDecisionResult {
  decision: "approve" | "deny" | string;
  redirect_url: string;
  code?: string | null;
  state?: string | null;
  error?: string | null;
}

export type OAuthParamValidationErrorKey =
  | "oauth.consent.err_missing_client"
  | "oauth.consent.err_missing_redirect"
  | "oauth.consent.err_invalid_response_type"
  | "oauth.consent.err_missing_pkce";

/**
 * Extracts OAuth 2.1 authorization query parameters from a URL search string.
 */
export function parseOAuthAuthorizeSearch(search: string): OAuthAuthorizeQueryParams {
  const sp = new URLSearchParams(search.startsWith("?") ? search.slice(1) : search);
  return {
    client_id: sp.get("client_id") ?? "",
    redirect_uri: sp.get("redirect_uri") ?? "",
    response_type: sp.get("response_type") ?? "",
    scope: sp.get("scope") ?? "",
    state: sp.get("state") ?? "",
    code_challenge: sp.get("code_challenge") ?? "",
    code_challenge_method: sp.get("code_challenge_method") ?? "",
    resource: sp.get("resource") ?? "",
  };
}

/**
 * Validates required OAuth 2.1 + PKCE S256 query parameters before fetching consent context.
 */
export function validateAuthorizeParams(
  params: OAuthAuthorizeQueryParams,
): OAuthParamValidationErrorKey | null {
  if (!params.client_id.trim()) {
    return "oauth.consent.err_missing_client";
  }
  if (!params.redirect_uri.trim()) {
    return "oauth.consent.err_missing_redirect";
  }
  if (params.response_type !== "code") {
    return "oauth.consent.err_invalid_response_type";
  }
  if (!params.code_challenge.trim() || params.code_challenge_method !== "S256") {
    return "oauth.consent.err_missing_pkce";
  }
  return null;
}

/**
 * Builds the backend authorization context preview URL preserving all OAuth parameters.
 */
export function buildAuthorizeContextUrl(params: OAuthAuthorizeQueryParams): string {
  const sp = new URLSearchParams();
  sp.set("client_id", params.client_id);
  sp.set("redirect_uri", params.redirect_uri);
  sp.set("response_type", params.response_type);
  if (params.scope) sp.set("scope", params.scope);
  if (params.state) sp.set("state", params.state);
  sp.set("code_challenge", params.code_challenge);
  sp.set("code_challenge_method", params.code_challenge_method);
  if (params.resource) sp.set("resource", params.resource);
  return `/api/v1/oauth/authorize/context?${sp.toString()}`;
}

/**
 * Builds the exact JSON payload for POST /api/v1/oauth/authorize/decision.
 */
export function buildAuthorizeDecisionPayload(
  params: OAuthAuthorizeQueryParams,
  selectedProjectUids: string[],
  decision: "approve" | "deny",
): OAuthAuthorizeDecisionPayload {
  return {
    client_id: params.client_id,
    redirect_uri: params.redirect_uri,
    response_type: params.response_type,
    ...(params.scope ? { scope: params.scope } : {}),
    ...(params.state ? { state: params.state } : {}),
    code_challenge: params.code_challenge,
    code_challenge_method: params.code_challenge_method,
    ...(params.resource ? { resource: params.resource } : {}),
    ...(decision === "approve" ? { project_uids: [...selectedProjectUids] } : {}),
    decision,
  };
}

export function isWriteScope(scope: OAuthScopeDescriptor): boolean {
  return scope.access_level.toLowerCase() === "write";
}

export function pickLocalizedScopeLabel(scope: OAuthScopeDescriptor, locale: Locale): string {
  if (locale === "en") {
    return scope.label_en || scope.label_zh || scope.scope;
  }
  return scope.label_zh || scope.label_en || scope.scope;
}

export function pickLocalizedRisks(ctx: OAuthAuthorizeContext, locale: Locale): string[] {
  if (locale === "en") {
    return ctx.risk_notices_en.length > 0 ? ctx.risk_notices_en : ctx.risk_notices_zh;
  }
  return ctx.risk_notices_zh.length > 0 ? ctx.risk_notices_zh : ctx.risk_notices_en;
}

export function formatExpiryMinutes(expiresInSecs: number): number {
  if (!Number.isFinite(expiresInSecs) || expiresInSecs <= 0) {
    return 1;
  }
  return Math.max(1, Math.round(expiresInSecs / 60));
}

export function registrationKindI18nKey(kind: string): string {
  switch (kind) {
    case "pre_registered":
      return "oauth.consent.reg_pre_registered";
    case "cimd":
      return "oauth.consent.reg_cimd";
    case "dynamic":
      return "oauth.consent.reg_dynamic";
    default:
      return "oauth.consent.reg_unknown";
  }
}

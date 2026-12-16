export interface ApiError {
  status: number;
  code: string;
  message_id: string;
  message: string;
  request_id?: string;
  details?: Record<string, unknown>;
}

export interface SessionUser {
  user_uid: string;
  username: string;
  username_norm: string;
  email: string | null;
  email_verified: boolean;
  locale: string;
  account_kind: string;
  team_role: string;
  can_create_project: boolean;
  must_change_password: boolean;
  status: string;
}

export interface AuthStatus {
  initialized: boolean;
  mail_enabled: boolean;
  default_locale: string;
  public_registration_enabled: boolean;
  authenticated: boolean;
  csrf_token: string | null;
  session_uid: string | null;
  user: SessionUser | null;
}

export interface SessionDevice {
  session_uid: string;
  device_label: string;
  source_ip: string;
  created_at_ms: number;
  expires_at_ms: number;
  is_current: boolean;
}

let currentCsrfToken: string | null = null;

export function setCsrfToken(token: string | null): void {
  currentCsrfToken = token;
}

export function getCsrfToken(): string | null {
  return currentCsrfToken;
}

export async function apiRequest<T>(
  path: string,
  options: {
    method?: string;
    body?: unknown;
    csrf?: boolean;
    idempotencyKey?: string;
  } = {},
): Promise<T> {
  const headers: Record<string, string> = {};
  if (options.body !== undefined) {
    headers["Content-Type"] = "application/json";
  }
  if (options.csrf && currentCsrfToken) {
    headers["X-CSRF-Token"] = currentCsrfToken;
  }
  if (options.idempotencyKey) {
    headers["Idempotency-Key"] = options.idempotencyKey;
  }
  const init: RequestInit = {
    method: options.method ?? "GET",
    headers,
    credentials: "same-origin",
  };
  if (options.body !== undefined) {
    init.body = JSON.stringify(options.body);
  }
  const resp = await fetch(path, init);
  const text = await resp.text();
  let data: unknown = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    data = null;
  }
  if (!resp.ok) {
    const errObj = (data && typeof data === "object" ? data : {}) as Record<string, unknown>;
    const err: ApiError = {
      status: resp.status,
      code: typeof errObj.code === "string" ? errObj.code : "HTTP_ERROR",
      message_id:
        typeof errObj.message_id === "string" ? errObj.message_id : "system.error.internal",
      message: typeof errObj.message === "string" ? errObj.message : resp.statusText,
      ...(typeof errObj.request_id === "string" ? { request_id: errObj.request_id } : {}),
      details: errObj,
    };
    throw err;
  }
  return data as T;
}

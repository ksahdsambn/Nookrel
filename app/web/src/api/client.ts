import type {
  ApiError,
  ApiErrorResponse,
  AuthStatus,
  CursorPage,
  ErrorCode,
  HealthSnapshot,
  SessionDevice,
  SessionUser,
  SupportedLocale,
  Translator,
  UserPrefs,
} from "../contracts/types";

export type {
  ApiError,
  ApiErrorResponse,
  AuthStatus,
  CursorPage,
  ErrorCode,
  HealthSnapshot,
  SessionDevice,
  SessionUser,
  SupportedLocale,
  Translator,
  UserPrefs,
};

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
      ...(typeof errObj.retryable === "boolean" ? { retryable: errObj.retryable } : {}),
      ...(typeof errObj.request_id === "string" ? { request_id: errObj.request_id } : {}),
      ...(typeof errObj.current_version === "number"
        ? { current_version: errObj.current_version }
        : {}),
      details: errObj,
    };
    throw err;
  }
  return data as T;
}

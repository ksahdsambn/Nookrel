// Frontend TypeScript contracts aligned with Rust nookrel-contracts & app/contracts/api-contract.json.

export type ErrorCode =
  | "VALIDATION_ERROR"
  | "UNAUTHORIZED"
  | "FORBIDDEN"
  | "NOT_FOUND"
  | "CONFLICT"
  | "VERSION_CONFLICT"
  | "RATE_LIMITED"
  | "EXTERNAL_TARGET_DENIED"
  | "INTERNAL_ERROR";

export interface ApiErrorResponse {
  code: ErrorCode;
  message_id: string;
  message: string;
  retryable: boolean;
  request_id: string;
  current_version?: number;
}

export interface CursorPage<T> {
  items: T[];
  next_cursor: number | null;
  has_more: boolean;
}

export interface HealthSnapshot {
  request_id: string;
  status: string;
  default_locale: "zh-CN" | "en";
  checked_at_rfc3339: string;
}

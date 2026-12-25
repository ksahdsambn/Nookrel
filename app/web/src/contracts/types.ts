// Frontend TypeScript contracts aligned with Rust nookrel-contracts & app/contracts/api-contract.json.

export const CONTRACT_SCHEMA_VERSION = "nookrel-api-contract/1" as const;

export const CANONICAL_ERROR_CODES = [
  "VALIDATION_ERROR",
  "UNAUTHORIZED",
  "FORBIDDEN",
  "NOT_FOUND",
  "CONFLICT",
  "VERSION_CONFLICT",
  "RATE_LIMITED",
  "EXTERNAL_TARGET_DENIED",
  "INTERNAL_ERROR",
] as const;

export type ErrorCode = (typeof CANONICAL_ERROR_CODES)[number];

export type SupportedLocale = "zh-CN" | "en";

export type Translator = (
  id: string,
  params?: Record<string, string | number | Date>,
) => string;

export interface ApiErrorResponse {
  code: ErrorCode;
  message_id: string;
  message: string;
  retryable: boolean;
  request_id: string;
  current_version?: number;
}

export interface ApiError {
  status: number;
  code: ErrorCode | (string & {});
  message_id: string;
  message: string;
  retryable?: boolean;
  request_id?: string;
  current_version?: number;
  details?: Record<string, unknown>;
}

export interface CursorPage<T> {
  items: T[];
  next_cursor: number | null;
  has_more: boolean;
}

export interface HealthSnapshot {
  request_id: string;
  status: string;
  default_locale: SupportedLocale;
  checked_at_rfc3339: string;
}

export type TeamRole = "root_admin" | "member" | (string & {});
export type AccountKind = "human" | "agent" | (string & {});

export interface SessionUser {
  user_uid: string;
  username: string;
  username_norm: string;
  email: string | null;
  email_verified: boolean;
  locale: string;
  account_kind: AccountKind;
  team_role: TeamRole;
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

export interface UserPrefs {
  default_home: "projects" | "mine";
  avatar_color: string;
  avatar_initials: string;
  timezone: string;
}

export interface WorkspaceBasicSettings {
  workspace_name: string;
  default_locale: string;
  default_timezone: string;
}

export type AdminSmtpTlsMode = "starttls" | "smtps" | "none";

export interface AdminSmtpConfigResponse {
  enabled: boolean;
  host: string;
  port: number;
  tls_mode: AdminSmtpTlsMode;
  username: string;
  has_password: boolean;
  password_fingerprint: string | null;
  from_addr: string;
  source: string;
}

export interface AdminSmtpUpdateRequest {
  enabled: boolean;
  host: string;
  port: number;
  tls_mode: AdminSmtpTlsMode;
  username: string;
  password?: string | null;
  clear_password?: boolean;
  from_addr: string;
}

export interface AdminSmtpTestRequest {
  to_addr: string;
}

export interface AdminSmtpTestResponse {
  ok: boolean;
  message: string;
}

export interface ProjectSummaryDto {
  project_uid: string;
  name: string;
  description: string;
  icon: string;
  color: string;
  visibility: string;
  status: string;
  owner_username: string | null;
  group_name: string;
  start_date: string | null;
  end_date: string | null;
  timezone: string;
  health_status: string;
  manual_progress: number | null;
  manual_progress_note: string;
  created_at_ms: number;
  updated_at_ms: number;
  archived_at_ms: number | null;
  my_role: string;
  starred: boolean;
  sort_order: number;
  last_visited_at_ms: number | null;
  total_top_tasks: number;
  done_top_tasks: number;
  open_task_count: number;
  completion_percent: number | null;
}

export interface ProjectDetailDto {
  project_uid: string;
  name: string;
  description: string;
  color: string;
  status: string;
  timezone: string;
  my_role: string;
}

export interface ProjectMemberDto {
  subject_uid: string;
  subject_kind: string;
  display_name: string;
  role: string;
  granted_actions: string;
}

export interface SearchHitDto {
  item_key: string;
  resource_type: string;
  resource_uid: string;
  parent_uid: string;
  project_uid: string;
  title: string;
  snippet: string;
  content_version: number;
  location_anchor: string;
  author_uid: string;
  updated_at_ms: number;
  index_version: number;
  score: number;
}

export interface SearchResponseDto {
  query: string;
  mode: string;
  embedding_enabled: boolean;
  index_version: number;
  total: number;
  hits: SearchHitDto[];
}

export interface NotificationItemDto {
  notif_uid: string;
  kind: string;
  title: string;
  detail: string;
  aggregate_count: number;
  read: boolean;
}

export interface NotificationInboxDto {
  unread_count: number;
  latest_seq: number;
  prefs: { muted: boolean; email_enabled: boolean };
  notifications: NotificationItemDto[];
}

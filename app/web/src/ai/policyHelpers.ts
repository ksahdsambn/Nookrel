import type { ApiError } from "../api/client";

export type PolicyTranslator = (
  id: string,
  params?: Record<string, string | number | Date>,
) => string;

export const LOW_RISK_PREAUTH_ACTIONS = [
  "auto_fill",
  "scheduled_update",
  "agent_delegated_write",
  "task_create",
  "task_update",
  "record_create",
  "record_update",
  "doc_append",
  "workbook_append",
] as const;

export const SIMULATOR_POLICY_ACTIONS = [
  ...LOW_RISK_PREAUTH_ACTIONS,
  "delete",
  "manage_members",
  "escalate_privileges",
  "read_platform_secrets",
  "clear_audit_logs",
] as const;

export const POLICY_CHANNELS = [
  "builtin_ai",
  "browser_agent",
  "rest",
  "mcp",
  "automation",
] as const;

export interface PreAuthScope {
  resource_kinds?: string[];
  resource_uids?: string[];
  field_uids?: string[];
}

export interface PreAuthorizationRecord {
  preauth_uid: string;
  project_uid: string;
  subject_uid: string;
  subject_kind: string;
  allowed_channels: string[];
  allowed_actions: string[];
  scope: PreAuthScope;
  max_per_run: number;
  max_cumulative: number;
  max_overwrite_count: number | null;
  window_secs: number;
  allow_auto_complete: boolean;
  status: string;
  granted_by_uid: string;
  revoked_by_uid?: string | null;
  revoke_reason?: string;
  expires_at_ms: number;
  created_at_ms: number;
  updated_at_ms?: number;
  revoked_at_ms?: number | null;
}

export type PolicyDecisionKind =
  | "forbidden"
  | "per_action_manual_confirm"
  | "auto_commit_pre_authorized"
  | "default_preview";

export interface PolicyAdjudicationRecord {
  adjudication_uid?: string;
  project_uid?: string;
  subject_uid?: string;
  channel?: string;
  action_kind?: string;
  run_key?: string;
  decision: PolicyDecisionKind | string;
  reason_code: string;
  reason: string;
  preauth_uid?: string | null;
  manual_approval_uid?: string | null;
  verification_required: boolean;
  auto_complete_permitted?: boolean;
  remaining_per_run?: number | null;
  remaining_cumulative?: number | null;
  remaining_overwrites?: number | null;
  item_count?: number;
  overwrite_count?: number;
  created_at_ms?: number;
}

export interface PlanPolicyPreviewInput {
  action_kind: string;
  resource_kind: string;
  item_count: number;
  overwrite_count: number;
}

export function policyDecisionLevel(decision: string): number {
  switch (decision) {
    case "forbidden":
      return 1;
    case "per_action_manual_confirm":
      return 2;
    case "auto_commit_pre_authorized":
      return 3;
    case "default_preview":
    default:
      return 4;
  }
}

export function policyDecisionLabel(t: PolicyTranslator, decision: string): string {
  switch (decision) {
    case "forbidden":
      return t("ai.policy.decision.forbidden");
    case "per_action_manual_confirm":
      return t("ai.policy.decision.manual");
    case "auto_commit_pre_authorized":
      return t("ai.policy.decision.preauth");
    case "default_preview":
      return t("ai.policy.decision.preview");
    default:
      return decision;
  }
}

export function preauthStatusLabel(t: PolicyTranslator, status: string): string {
  switch (status) {
    case "active":
      return t("ai.preauth.status.active");
    case "revoked":
      return t("ai.preauth.status.revoked");
    case "expired":
      return t("ai.preauth.status.expired");
    default:
      return status;
  }
}

export function policyActionLabel(t: PolicyTranslator, action: string): string {
  switch (action) {
    case "auto_fill":
      return t("ai.policy.action.auto_fill");
    case "scheduled_update":
      return t("ai.policy.action.scheduled_update");
    case "agent_delegated_write":
      return t("ai.policy.action.agent_delegated_write");
    case "task_create":
      return t("ai.policy.action.task_create");
    case "task_update":
      return t("ai.policy.action.task_update");
    case "record_create":
      return t("ai.policy.action.record_create");
    case "record_update":
      return t("ai.policy.action.record_update");
    case "doc_append":
      return t("ai.policy.action.doc_append");
    case "workbook_append":
      return t("ai.policy.action.workbook_append");
    case "delete":
    case "bulk_delete":
      return t("ai.policy.action.delete");
    case "manage_members":
      return t("ai.policy.action.manage_members");
    case "escalate_privileges":
      return t("ai.policy.action.escalate_privileges");
    case "read_platform_secrets":
      return t("ai.policy.action.read_platform_secrets");
    case "clear_audit_logs":
      return t("ai.policy.action.clear_audit_logs");
    default:
      return action;
  }
}

export function policyChannelLabel(t: PolicyTranslator, channel: string): string {
  switch (channel) {
    case "builtin_ai":
      return t("ai.policy.channel.builtin_ai");
    case "browser_agent":
      return t("ai.policy.channel.browser_agent");
    case "rest":
      return t("ai.policy.channel.rest");
    case "mcp":
      return t("ai.policy.channel.mcp");
    case "automation":
      return t("ai.policy.channel.automation");
    default:
      return channel;
  }
}

export function formatPolicyReason(
  t: PolicyTranslator,
  reasonCode: string,
  fallback?: string,
): string {
  switch (reasonCode) {
    case "AUTHORIZATION_DENIED":
    case "PROJECT_AI_POLICY_DENIED":
    case "PROJECT_AI_SCOPE_DENIED":
      return t("ai.policy.reason.auth_denied");
    case "FORBIDDEN_ACTION":
      return t("ai.policy.reason.forbidden_action");
    case "OUTBOUND_POLICY_FORBIDDEN":
      return t("ai.policy.reason.outbound_forbidden");
    case "HIGH_RISK_ACTION":
    case "HIGH_RISK_ACTION_REQUIRES_CONFIRM":
    case "HIGH_RISK_MANUAL_CONFIRM":
      return t("ai.policy.reason.high_risk_manual");
    case "UNAPPROVED_OUTBOUND_TARGET":
      return t("ai.policy.reason.unapproved_outbound");
    case "MANUAL_APPROVAL_NOT_REUSABLE":
      return t("ai.policy.reason.approval_not_reusable");
    case "OVERWRITE_LIMIT_UNSET":
      return t("ai.policy.reason.overwrite_unset");
    case "OVERWRITE_LIMIT_EXCEEDED":
      return t("ai.policy.reason.overwrite_exceeded");
    case "PER_RUN_LIMIT_EXCEEDED":
      return t("ai.policy.reason.per_run_exceeded");
    case "CUMULATIVE_LIMIT_EXCEEDED":
      return t("ai.policy.reason.cumulative_exceeded");
    case "PRE_AUTHORIZED":
    case "AUTO_COMMIT_PRE_AUTHORIZED":
      return t("ai.policy.reason.pre_authorized");
    case "PREVIEW_REQUIRED":
    case "DEFAULT_PREVIEW":
      return t("ai.policy.reason.preview_required");
    case "PROJECT_ADMIN_REQUIRED":
      return t("ai.policy.reason.project_admin_required");
    case "HIGH_RISK_ACTION_NOT_PREAUTHORIZABLE":
      return t("ai.policy.reason.high_risk_not_preauth");
    default:
      return fallback && fallback.trim() ? fallback : reasonCode;
  }
}

export function formatPolicyError(t: PolicyTranslator, err: unknown): string {
  if (err && typeof err === "object") {
    const apiErr = err as Partial<ApiError>;
    if (typeof apiErr.code === "string" && apiErr.code.trim()) {
      const formatted = formatPolicyReason(t, apiErr.code, apiErr.message);
      if (formatted && formatted !== apiErr.code) return formatted;
    }
    if (typeof apiErr.message === "string" && apiErr.message.trim()) {
      return apiErr.message;
    }
  }
  return err instanceof Error ? err.message : String(err);
}

export function parseNullablePositiveInt(
  raw: string | number | null | undefined,
): number | null {
  if (raw === null || raw === undefined) return null;
  const trimmed = String(raw).trim();
  if (!trimmed) return null;
  if (!/^\d+$/.test(trimmed)) return Number.NaN;
  const n = Number.parseInt(trimmed, 10);
  return n >= 1 ? n : Number.NaN;
}

export function inferPlanPolicyPreview(
  items: ReadonlyArray<{
    selected?: boolean;
    item_status?: string;
    resource_kind: string;
    action_kind: string;
  }>,
  activeItemsFallback: number,
): PlanPolicyPreviewInput {
  const active = items.filter(
    (it) => it.item_status !== "canceled" && it.selected !== false,
  );
  const count = Math.max(1, activeItemsFallback || active.length || 1);
  if (active.some((it) => it.action_kind === "delete")) {
    return {
      action_kind: "delete",
      resource_kind: active[0]?.resource_kind ?? "table_record",
      item_count: count,
      overwrite_count: 0,
    };
  }
  const first = active[0];
  const resourceKind = first?.resource_kind ?? "table_record";
  const updateCount = active.filter((it) => it.action_kind === "update").length;
  let actionKind = "record_update";
  if (resourceKind === "task") {
    actionKind = first?.action_kind === "create" ? "task_create" : "task_update";
  } else if (resourceKind === "doc") {
    actionKind = "doc_append";
  } else if (resourceKind === "workbook") {
    actionKind = "workbook_append";
  } else {
    actionKind = first?.action_kind === "create" ? "record_create" : "record_update";
  }
  return {
    action_kind: actionKind,
    resource_kind: resourceKind,
    item_count: count,
    overwrite_count: updateCount,
  };
}

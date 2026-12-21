import type { ApiError } from "../api/client";

export type ApprovalTranslator = (
  id: string,
  params?: Record<string, string | number | Date>,
) => string;

export interface ApprovalRecordSummary {
  approval_uid: string;
  plan_uid: string;
  project_uid: string;
  approval_kind: string;
  channel: string;
  initiator_uid: string;
  initiator_kind: string;
  executor_uid: string;
  executor_kind: string;
  bound_plan_hash: string;
  status: string;
  decision_mode?: string;
  preauth_uid?: string | null;
  decided_by_uid?: string | null;
  decided_by_kind?: string | null;
  decision_reason?: string;
  lock_verified_at_ms?: number | null;
  verified_resource_keys?: string[];
  consumed_by_run_uid?: string | null;
  consumed_at_ms?: number | null;
  expires_at_ms: number;
  created_at_ms: number;
  updated_at_ms: number;
  decided_at_ms?: number | null;
  is_expired?: boolean;
  has_conflicts?: boolean;
  plan_changed?: boolean;
  can_approve?: boolean;
  block_reason?: string | null;
  recovery_options?: string[];
}

export function selectLatestApproval<T extends { created_at_ms: number; updated_at_ms?: number }>(
  list: readonly T[],
): T | null {
  if (!Array.isArray(list) || list.length === 0) return null;
  let best = list[0]!;
  for (let i = 1; i < list.length; i += 1) {
    const cur = list[i]!;
    if (
      cur.created_at_ms > best.created_at_ms ||
      (cur.created_at_ms === best.created_at_ms &&
        (cur.updated_at_ms ?? 0) > (best.updated_at_ms ?? 0))
    ) {
      best = cur;
    }
  }
  return best;
}

export function canRevokeApproval(
  approval: Pick<ApprovalRecordSummary, "status" | "consumed_at_ms"> | null | undefined,
): boolean {
  if (!approval) return false;
  if (approval.status === "pending") return true;
  if (approval.status === "approved" && !approval.consumed_at_ms) return true;
  return false;
}

export function isApprovalConflictLikeError(e: unknown): boolean {
  if (!e || typeof e !== "object") return false;
  const obj = e as Partial<ApiError>;
  return (
    obj.code === "VERSION_CONFLICT" ||
    obj.code === "PLAN_EXPIRED" ||
    obj.code === "APPROVAL_EXPIRED" ||
    obj.code === "PLAN_CHANGED" ||
    obj.code === "PLAN_CONFLICT" ||
    obj.code === "STALE_PLAN"
  );
}

export function approvalStatusLabel(t: ApprovalTranslator, status: string): string {
  switch (status) {
    case "pending":
      return t("ai.approval.status.pending");
    case "approved":
      return t("ai.approval.status.approved");
    case "rejected":
      return t("ai.approval.status.rejected");
    case "revoked":
      return t("ai.approval.status.revoked");
    case "expired":
      return t("ai.approval.status.expired");
    case "superseded":
      return t("ai.approval.status.superseded");
    case "consumed":
      return t("ai.approval.status.consumed");
    default:
      return status;
  }
}

export function formatApprovalError(t: ApprovalTranslator, e: unknown): string {
  if (e && typeof e === "object") {
    const err = e as Partial<ApiError>;
    switch (err.code) {
      case "AGENT_SELF_APPROVAL_FORBIDDEN":
        return t("ai.approval.error.agent_forbidden");
      case "APPROVER_WRITE_PERMISSION_REQUIRED":
        return t("ai.approval.error.write_perm_required");
      case "PERMISSION_CHANGED":
        return t("ai.approval.error.permission_changed");
      case "DELIVERABLE_REVIEW_NOT_WRITE_APPROVAL":
        return t("ai.approval.error.deliverable_review_not_write");
      case "APPROVAL_EXPIRED":
      case "PLAN_EXPIRED":
        return t("ai.approval.error.expired");
      case "PLAN_CHANGED":
        return t("ai.approval.error.plan_changed");
      case "VERSION_CONFLICT":
        return t("ai.approval.error.version_conflict");
      case "RESOURCE_LOCKED": {
        const resourceKey =
          typeof err.details?.resource_key === "string" && err.details.resource_key.trim()
            ? err.details.resource_key
            : t("ai.plan.none");
        return t("ai.approval.error.resource_locked", { resourceKey });
      }
      case "APPROVAL_ALREADY_DECIDED":
        return t("ai.approval.error.already_decided");
      default:
        break;
    }
    if (typeof err.message === "string" && err.message.trim()) {
      return err.message;
    }
  }
  return e instanceof Error ? e.message : String(e);
}

export function buildPlanDeepLink(projectUid: string, planUid: string): string {
  return `/projects/${encodeURIComponent(projectUid)}?plan=${encodeURIComponent(planUid)}`;
}

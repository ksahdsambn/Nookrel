import type { ApiError } from "../api/client";

export type ExecutionTranslator = (
  id: string,
  params?: Record<string, string | number | Date>,
) => string;

export const ALL_AI_RUN_STATES = [
  "preparing",
  "pending_confirmation",
  "running",
  "succeeded",
  "partial_failed",
  "failed",
  "canceled",
  "restored",
] as const;

export type AiRunStatus = (typeof ALL_AI_RUN_STATES)[number];

export interface AiRunStepRecord {
  step_uid: string;
  run_uid?: string;
  plan_item_uid: string;
  seq_no: number;
  resource_kind: string;
  resource_uid: string | null;
  action_kind: string;
  expected_version?: number | null;
  applied_version?: number | null;
  status: string;
  readback_verified: boolean;
  readback_error?: string;
  attempt_count: number;
  error_code?: string;
  error_message?: string;
  started_at_ms?: number | null;
  finished_at_ms?: number | null;
}

export interface AiRunRestoreConflict {
  step_uid?: string;
  resource_kind: string;
  resource_uid: string;
  expected_version?: number | null;
  current_version?: number | null;
  reason?: string;
}

export interface AiRunRecoveryReport {
  restored_count?: number;
  conflict_count?: number;
  conflicts?: AiRunRestoreConflict[];
}

export interface AiRunDetail {
  run_uid: string;
  project_uid: string;
  plan_uid: string;
  approval_uid?: string | null;
  preauth_uid?: string | null;
  batch_uid: string;
  channel: string;
  initiator_uid: string;
  initiator_kind: string;
  executor_uid: string;
  executor_kind: string;
  approver_uid?: string | null;
  model_uid?: string | null;
  model_id?: string | null;
  tool_names?: string[];
  input_versions?: unknown;
  status: AiRunStatus | string;
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  total_steps: number;
  succeeded_steps: number;
  failed_steps: number;
  skipped_steps: number;
  cancel_requested?: boolean;
  idempotency_key?: string | null;
  error_summary?: string;
  recovery_report?: AiRunRecoveryReport | null;
  started_at_ms?: number | null;
  finished_at_ms?: number | null;
  created_at_ms: number;
  updated_at_ms?: number;
  steps?: AiRunStepRecord[];
}

export function runStatusLabel(t: ExecutionTranslator, status: string): string {
  switch (status) {
    case "preparing":
      return t("ai.run.status.preparing");
    case "pending_confirmation":
      return t("ai.run.status.pending_confirmation");
    case "running":
      return t("ai.run.status.running");
    case "succeeded":
      return t("ai.run.status.succeeded");
    case "partial_failed":
      return t("ai.run.status.partial_failed");
    case "failed":
      return t("ai.run.status.failed");
    case "canceled":
      return t("ai.run.status.canceled");
    case "restored":
      return t("ai.run.status.restored");
    default:
      return status;
  }
}

export function runStepStatusLabel(t: ExecutionTranslator, status: string): string {
  switch (status) {
    case "pending":
      return t("ai.run.step_status.pending");
    case "running":
      return t("ai.run.step_status.running");
    case "succeeded":
      return t("ai.run.step_status.succeeded");
    case "failed":
      return t("ai.run.step_status.failed");
    case "canceled":
      return t("ai.run.step_status.canceled");
    case "restored":
      return t("ai.run.step_status.restored");
    case "restore_conflict":
      return t("ai.run.step_status.restore_conflict");
    default:
      return status;
  }
}

export function canCancelRun(run: Pick<AiRunDetail, "status"> | null | undefined): boolean {
  if (!run) return false;
  return (
    run.status === "preparing" ||
    run.status === "pending_confirmation" ||
    run.status === "running"
  );
}

export function canRetryRun(run: Pick<AiRunDetail, "status"> | null | undefined): boolean {
  if (!run) return false;
  return run.status === "partial_failed" || run.status === "failed";
}

export function canRestoreRun(
  run: Pick<AiRunDetail, "status" | "succeeded_steps"> | null | undefined,
): boolean {
  if (!run) return false;
  if (run.succeeded_steps <= 0) return false;
  return (
    run.status === "succeeded" ||
    run.status === "partial_failed" ||
    run.status === "canceled"
  );
}

export function extractRestoreConflicts(
  run: Pick<AiRunDetail, "recovery_report" | "steps"> | null | undefined,
): AiRunRestoreConflict[] {
  if (!run) return [];
  const fromReport = Array.isArray(run.recovery_report?.conflicts)
    ? run.recovery_report!.conflicts
    : [];
  if (fromReport.length > 0) return fromReport;
  const steps = Array.isArray(run.steps) ? run.steps : [];
  return steps
    .filter((s) => s.status === "restore_conflict")
    .map((s) => ({
      step_uid: s.step_uid,
      resource_kind: s.resource_kind,
      resource_uid: s.resource_uid ?? "",
      expected_version: s.applied_version ?? null,
      current_version: null,
      reason: s.error_message || s.error_code || "manual_edit_detected",
    }));
}

export function selectLatestRun<T extends { created_at_ms: number; updated_at_ms?: number }>(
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

export function formatRunError(t: ExecutionTranslator, err: unknown): string {
  if (err && typeof err === "object") {
    const apiErr = err as Partial<ApiError>;
    switch (apiErr.code) {
      case "AGENT_APPROVAL_REQUIRED":
        return t("ai.run.error.agent_approval_required");
      case "AGENT_SELF_APPROVAL_FORBIDDEN":
        return t("ai.approval.error.agent_forbidden");
      case "APPROVAL_ALREADY_CONSUMED":
        return t("ai.run.error.approval_consumed");
      case "READBACK_VERIFICATION_FAILED":
        return t("ai.run.error.readback_failed");
      case "RUN_NOT_RETRYABLE":
        return t("ai.run.error.not_retryable");
      case "RUN_NOT_RESTORABLE":
        return t("ai.run.error.not_restorable");
      case "VERSION_CONFLICT":
        return t("ai.approval.error.version_conflict");
      default:
        break;
    }
    if (typeof apiErr.message === "string" && apiErr.message.trim()) {
      return apiErr.message;
    }
  }
  return err instanceof Error ? err.message : String(err);
}

export function buildRunDeepLink(projectUid: string, runUid: string): string {
  return `/projects/${encodeURIComponent(projectUid)}?run=${encodeURIComponent(runUid)}`;
}

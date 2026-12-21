import { describe, expect, it } from "vitest";
import { formatMessage } from "../i18n/index";
import en from "../i18n/locales/en.json";
import zhCn from "../i18n/locales/zh-CN.json";
import {
  approvalStatusLabel,
  buildPlanDeepLink,
  canRevokeApproval,
  formatApprovalError,
  isApprovalConflictLikeError,
  selectLatestApproval,
} from "./approvalHelpers";

const tZh = (id: string, params?: Record<string, string | number | Date>) =>
  formatMessage("zh-CN", zhCn, id, params);
const tEn = (id: string, params?: Record<string, string | number | Date>) =>
  formatMessage("en", en, id, params);

describe("approvalHelpers (T119)", () => {
  it("selects the newest approval by created_at_ms and updated_at_ms", () => {
    expect(selectLatestApproval([])).toBeNull();
    const older = { approval_uid: "apr-1", created_at_ms: 1000, updated_at_ms: 1000 };
    const newer = { approval_uid: "apr-2", created_at_ms: 2000, updated_at_ms: 2000 };
    const tieLater = { approval_uid: "apr-3", created_at_ms: 2000, updated_at_ms: 2500 };
    expect(selectLatestApproval([older, newer])?.approval_uid).toBe("apr-2");
    expect(selectLatestApproval([older, newer, tieLater])?.approval_uid).toBe("apr-3");
  });

  it("allows revoke only on pending or unconsumed approved approvals", () => {
    expect(canRevokeApproval(null)).toBe(false);
    expect(canRevokeApproval({ status: "pending", consumed_at_ms: null })).toBe(true);
    expect(canRevokeApproval({ status: "approved", consumed_at_ms: null })).toBe(true);
    expect(canRevokeApproval({ status: "approved", consumed_at_ms: 1700000000000 })).toBe(false);
    expect(canRevokeApproval({ status: "rejected", consumed_at_ms: null })).toBe(false);
    expect(canRevokeApproval({ status: "revoked", consumed_at_ms: null })).toBe(false);
    expect(canRevokeApproval({ status: "expired", consumed_at_ms: null })).toBe(false);
    expect(canRevokeApproval({ status: "superseded", consumed_at_ms: null })).toBe(false);
  });

  it("detects conflict-like approval errors cleanly", () => {
    expect(isApprovalConflictLikeError({ status: 409, code: "VERSION_CONFLICT" })).toBe(true);
    expect(isApprovalConflictLikeError({ status: 409, code: "APPROVAL_EXPIRED" })).toBe(true);
    expect(isApprovalConflictLikeError({ status: 409, code: "PLAN_CHANGED" })).toBe(true);
    expect(isApprovalConflictLikeError({ status: 409, code: "RESOURCE_LOCKED" })).toBe(false);
    expect(isApprovalConflictLikeError({ status: 403, code: "AGENT_SELF_APPROVAL_FORBIDDEN" })).toBe(
      false,
    );
  });

  it("formats all T119 approval errors and statuses bilingually in zh-CN and en", () => {
    const codes = [
      "AGENT_SELF_APPROVAL_FORBIDDEN",
      "APPROVER_WRITE_PERMISSION_REQUIRED",
      "PERMISSION_CHANGED",
      "DELIVERABLE_REVIEW_NOT_WRITE_APPROVAL",
      "APPROVAL_EXPIRED",
      "PLAN_CHANGED",
      "VERSION_CONFLICT",
      "APPROVAL_ALREADY_DECIDED",
    ];
    for (const code of codes) {
      const zhMsg = formatApprovalError(tZh, { status: 409, code, message: "fallback" });
      const enMsg = formatApprovalError(tEn, { status: 409, code, message: "fallback" });
      expect(zhMsg).not.toBe("fallback");
      expect(enMsg).not.toBe("fallback");
      expect(zhMsg).not.toEqual(enMsg);
    }

    const lockedZh = formatApprovalError(tZh, {
      status: 409,
      code: "RESOURCE_LOCKED",
      message: "locked",
      details: { resource_key: "doc:doc-123" },
    });
    const lockedEn = formatApprovalError(tEn, {
      status: 409,
      code: "RESOURCE_LOCKED",
      message: "locked",
      details: { resource_key: "doc:doc-123" },
    });
    expect(lockedZh).toContain("doc:doc-123");
    expect(lockedEn).toContain("doc:doc-123");

    for (const st of ["pending", "approved", "rejected", "revoked", "expired", "superseded", "consumed"]) {
      expect(approvalStatusLabel(tZh, st)).not.toBe(st);
      expect(approvalStatusLabel(tEn, st)).not.toBe(st);
    }
  });

  it("builds URL-safe plan deep links", () => {
    expect(buildPlanDeepLink("prj-abc", "pln-123")).toBe("/projects/prj-abc?plan=pln-123");
  });
});

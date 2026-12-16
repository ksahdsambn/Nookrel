import { describe, expect, it } from "vitest";
import { formatMessage } from "../i18n/index";
import en from "../i18n/locales/en.json";
import zhCn from "../i18n/locales/zh-CN.json";
import {
  formatPolicyError,
  formatPolicyReason,
  inferPlanPolicyPreview,
  LOW_RISK_PREAUTH_ACTIONS,
  parseNullablePositiveInt,
  policyActionLabel,
  policyChannelLabel,
  policyDecisionLabel,
  policyDecisionLevel,
  preauthStatusLabel,
  SIMULATOR_POLICY_ACTIONS,
} from "./policyHelpers";

const tZh = (id: string, params?: Record<string, string | number | Date>) =>
  formatMessage("zh-CN", zhCn, id, params);
const tEn = (id: string, params?: Record<string, string | number | Date>) =>
  formatMessage("en", en, id, params);

describe("policyHelpers (T120)", () => {
  it("enforces 4-level precedence ranking (Forbidden < Manual < PreAuth < Preview)", () => {
    expect(policyDecisionLevel("forbidden")).toBe(1);
    expect(policyDecisionLevel("per_action_manual_confirm")).toBe(2);
    expect(policyDecisionLevel("auto_commit_pre_authorized")).toBe(3);
    expect(policyDecisionLevel("default_preview")).toBe(4);
    expect(policyDecisionLevel("forbidden")).toBeLessThan(
      policyDecisionLevel("per_action_manual_confirm"),
    );
    expect(policyDecisionLevel("per_action_manual_confirm")).toBeLessThan(
      policyDecisionLevel("auto_commit_pre_authorized"),
    );
    expect(policyDecisionLevel("auto_commit_pre_authorized")).toBeLessThan(
      policyDecisionLevel("default_preview"),
    );
  });

  it("parses nullable positive integers cleanly for optional max_overwrite_count", () => {
    expect(parseNullablePositiveInt("")).toBeNull();
    expect(parseNullablePositiveInt("   ")).toBeNull();
    expect(parseNullablePositiveInt(null)).toBeNull();
    expect(parseNullablePositiveInt(undefined)).toBeNull();
    expect(parseNullablePositiveInt("5")).toBe(5);
    expect(parseNullablePositiveInt(8)).toBe(8);
    expect(Number.isNaN(parseNullablePositiveInt(0))).toBe(true);
    expect(Number.isNaN(parseNullablePositiveInt(-2))).toBe(true);
    expect(Number.isNaN(parseNullablePositiveInt(1.5))).toBe(true);
    expect(Number.isNaN(parseNullablePositiveInt("0"))).toBe(true);
    expect(Number.isNaN(parseNullablePositiveInt("-2"))).toBe(true);
    expect(Number.isNaN(parseNullablePositiveInt("abc"))).toBe(true);
  });

  it("excludes high-risk and forbidden actions from the low-risk pre-auth whitelist", () => {
    const whitelist = new Set<string>(LOW_RISK_PREAUTH_ACTIONS);
    expect(whitelist.has("delete")).toBe(false);
    expect(whitelist.has("manage_members")).toBe(false);
    expect(whitelist.has("escalate_privileges")).toBe(false);
    expect(whitelist.has("read_platform_secrets")).toBe(false);
    expect(whitelist.has("clear_audit_logs")).toBe(false);
    expect(whitelist.has("record_update")).toBe(true);
    expect(whitelist.has("auto_fill")).toBe(true);
  });

  it("formats all T120 decisions, statuses, actions, channels, and reason codes bilingually", () => {
    for (const d of [
      "forbidden",
      "per_action_manual_confirm",
      "auto_commit_pre_authorized",
      "default_preview",
    ]) {
      expect(policyDecisionLabel(tZh, d)).not.toBe(d);
      expect(policyDecisionLabel(tEn, d)).not.toBe(d);
      expect(policyDecisionLabel(tZh, d)).not.toEqual(policyDecisionLabel(tEn, d));
    }

    for (const st of ["active", "revoked", "expired"]) {
      expect(preauthStatusLabel(tZh, st)).not.toBe(st);
      expect(preauthStatusLabel(tEn, st)).not.toBe(st);
    }

    for (const act of SIMULATOR_POLICY_ACTIONS) {
      expect(policyActionLabel(tZh, act)).not.toBe(act);
      expect(policyActionLabel(tEn, act)).not.toBe(act);
    }

    for (const ch of ["builtin_ai", "browser_agent", "rest", "mcp", "automation"]) {
      expect(policyChannelLabel(tZh, ch)).not.toBe(ch);
      expect(policyChannelLabel(tEn, ch)).not.toBe(ch);
    }

    const reasonCodes = [
      "AUTHORIZATION_DENIED",
      "PROJECT_AI_POLICY_DENIED",
      "PROJECT_AI_SCOPE_DENIED",
      "FORBIDDEN_ACTION",
      "OUTBOUND_POLICY_FORBIDDEN",
      "HIGH_RISK_ACTION",
      "HIGH_RISK_ACTION_REQUIRES_CONFIRM",
      "UNAPPROVED_OUTBOUND_TARGET",
      "MANUAL_APPROVAL_NOT_REUSABLE",
      "OVERWRITE_LIMIT_UNSET",
      "OVERWRITE_LIMIT_EXCEEDED",
      "PER_RUN_LIMIT_EXCEEDED",
      "CUMULATIVE_LIMIT_EXCEEDED",
      "PRE_AUTHORIZED",
      "PREVIEW_REQUIRED",
      "PROJECT_ADMIN_REQUIRED",
      "HIGH_RISK_ACTION_NOT_PREAUTHORIZABLE",
    ];
    for (const code of reasonCodes) {
      const zhText = formatPolicyReason(tZh, code, "fallback");
      const enText = formatPolicyReason(tEn, code, "fallback");
      expect(zhText).not.toBe("fallback");
      expect(enText).not.toBe("fallback");
      expect(zhText).not.toEqual(enText);
    }

    expect(
      formatPolicyError(tEn, {
        status: 403,
        code: "PROJECT_ADMIN_REQUIRED",
        message: "raw",
      }),
    ).not.toBe("raw");
  });

  it("infers plan policy preview inputs accurately including delete escalation", () => {
    const updatePreview = inferPlanPolicyPreview(
      [
        { resource_kind: "table_record", action_kind: "update", selected: true, item_status: "active" },
        { resource_kind: "table_record", action_kind: "update", selected: true, item_status: "active" },
      ],
      2,
    );
    expect(updatePreview).toEqual({
      action_kind: "record_update",
      resource_kind: "table_record",
      item_count: 2,
      overwrite_count: 2,
    });

    const deletePreview = inferPlanPolicyPreview(
      [
        { resource_kind: "task", action_kind: "update", selected: true, item_status: "active" },
        { resource_kind: "task", action_kind: "delete", selected: true, item_status: "active" },
      ],
      2,
    );
    expect(deletePreview.action_kind).toBe("delete");
  });
});

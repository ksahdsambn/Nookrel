import { describe, expect, it } from "vitest";
import { formatMessage } from "../i18n/index";
import en from "../i18n/locales/en.json";
import zhCn from "../i18n/locales/zh-CN.json";
import {
  ALL_AI_RUN_STATES,
  buildRunDeepLink,
  canCancelRun,
  canRestoreRun,
  canRetryRun,
  extractRestoreConflicts,
  formatRunError,
  runStatusLabel,
  runStepStatusLabel,
  selectLatestRun,
} from "./executionHelpers";

const tZh = (id: string, params?: Record<string, string | number | Date>) =>
  formatMessage("zh-CN", zhCn, id, params);
const tEn = (id: string, params?: Record<string, string | number | Date>) =>
  formatMessage("en", en, id, params);

describe("executionHelpers (T121)", () => {
  it("localizes all 8 PRD §10.4 run states and 7 step states in zh-CN and en", () => {
    expect(ALL_AI_RUN_STATES).toHaveLength(8);
    for (const st of ALL_AI_RUN_STATES) {
      const zh = runStatusLabel(tZh, st);
      const enText = runStatusLabel(tEn, st);
      expect(zh).not.toBe(st);
      expect(enText).not.toBe(st);
      expect(zh).not.toEqual(enText);
    }

    for (const stepSt of [
      "pending",
      "running",
      "succeeded",
      "failed",
      "canceled",
      "restored",
      "restore_conflict",
    ]) {
      expect(runStepStatusLabel(tZh, stepSt)).not.toBe(stepSt);
      expect(runStepStatusLabel(tEn, stepSt)).not.toBe(stepSt);
    }
  });

  it("computes cancel, retry, and restore eligibility accurately", () => {
    expect(canCancelRun({ status: "preparing" })).toBe(true);
    expect(canCancelRun({ status: "pending_confirmation" })).toBe(true);
    expect(canCancelRun({ status: "running" })).toBe(true);
    expect(canCancelRun({ status: "succeeded" })).toBe(false);

    expect(canRetryRun({ status: "partial_failed" })).toBe(true);
    expect(canRetryRun({ status: "failed" })).toBe(true);
    expect(canRetryRun({ status: "succeeded" })).toBe(false);
    expect(canRetryRun({ status: "restored" })).toBe(false);

    expect(canRestoreRun({ status: "succeeded", succeeded_steps: 2 })).toBe(true);
    expect(canRestoreRun({ status: "partial_failed", succeeded_steps: 1 })).toBe(true);
    expect(canRestoreRun({ status: "canceled", succeeded_steps: 1 })).toBe(true);
    expect(canRestoreRun({ status: "failed", succeeded_steps: 0 })).toBe(false);
    expect(canRestoreRun({ status: "restored", succeeded_steps: 2 })).toBe(false);
  });

  it("extracts restore conflicts from recovery_report or step statuses", () => {
    expect(
      extractRestoreConflicts({
        recovery_report: {
          conflicts: [
            {
              resource_kind: "task",
              resource_uid: "tsk-1",
              expected_version: 2,
              current_version: 3,
              reason: "manual_edit",
            },
          ],
        },
        steps: [],
      }),
    ).toHaveLength(1);

    const fromSteps = extractRestoreConflicts({
      recovery_report: null,
      steps: [
        {
          step_uid: "stp-1",
          plan_item_uid: "pit-1",
          seq_no: 1,
          resource_kind: "task",
          resource_uid: "tsk-9",
          action_kind: "update",
          applied_version: 2,
          status: "restore_conflict",
          readback_verified: true,
          attempt_count: 1,
        },
      ],
    });
    expect(fromSteps).toHaveLength(1);
    expect(fromSteps[0]!.resource_uid).toBe("tsk-9");
  });

  it("selects newest run, formats run errors bilingually, and builds deep links", () => {
    expect(selectLatestRun([])).toBeNull();
    expect(
      selectLatestRun([
        { run_uid: "run-1", created_at_ms: 100 },
        { run_uid: "run-2", created_at_ms: 200 },
      ])?.run_uid,
    ).toBe("run-2");

    for (const code of [
      "AGENT_APPROVAL_REQUIRED",
      "APPROVAL_ALREADY_CONSUMED",
      "READBACK_VERIFICATION_FAILED",
      "RUN_NOT_RETRYABLE",
      "RUN_NOT_RESTORABLE",
    ]) {
      expect(formatRunError(tZh, { code, message: "raw" })).not.toBe("raw");
      expect(formatRunError(tEn, { code, message: "raw" })).not.toBe("raw");
    }

    expect(buildRunDeepLink("prj-1", "run-abc")).toBe("/projects/prj-1?run=run-abc");
  });
});

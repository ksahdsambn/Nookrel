import { describe, expect, it } from "vitest";
import { formatMessage } from "../i18n/index";
import en from "../i18n/locales/en.json";
import zhCn from "../i18n/locales/zh-CN.json";
import {
  countSelectedPlanItems,
  formatPlanningError,
  makePlanningIdempotencyKey,
  projectPlanStatusLabel,
  type ProjectPlanDetail,
} from "./planningHelpers";

const tZh = (id: string, params?: Record<string, string | number | Date>) =>
  formatMessage("zh-CN", zhCn, id, params);
const tEn = (id: string, params?: Record<string, string | number | Date>) =>
  formatMessage("en", en, id, params);

describe("planningHelpers (T122)", () => {
  it("counts selected modules, lists, and tasks accurately after partial cancellation", () => {
    expect(countSelectedPlanItems(null)).toEqual({ modules: 0, lists: 0, tasks: 0, total: 0 });
    const plan: ProjectPlanDetail = {
      project_plan_uid: "ppl-1",
      initiator_uid: "usr-1",
      idempotency_key: "idem-1",
      template_key: "software_dev",
      status: "preview",
      project_draft: { name: "Demo", description: "", timezone: "Asia/Shanghai" },
      modules_draft: [
        { item_key: "mod-1", kind: "tasks", label: "Tasks", selected: true },
        { item_key: "mod-2", kind: "docs", label: "Docs", selected: false },
      ],
      lists_draft: [{ item_key: "lst-1", name: "Backlog", selected: true }],
      tasks_draft: [
        { item_key: "tsk-1", title: "Task A", selected: true },
        { item_key: "tsk-2", title: "Task B", selected: false },
        { item_key: "tsk-3", title: "Task C", selected: true },
      ],
    };
    expect(countSelectedPlanItems(plan)).toEqual({ modules: 1, lists: 1, tasks: 2, total: 4 });
  });

  it("localizes planning statuses and errors bilingually in zh-CN and en", () => {
    for (const st of ["preview", "committed", "partial_failed", "canceled"]) {
      const zh = projectPlanStatusLabel(tZh, st);
      const enText = projectPlanStatusLabel(tEn, st);
      expect(zh).not.toBe(st);
      expect(enText).not.toBe(st);
      expect(zh).not.toEqual(enText);
    }

    for (const code of [
      "PROJECT_CREATE_FORBIDDEN",
      "UNAUTHORIZED_ASSIGNEE",
      "EMPTY_PLAN_PROMPT",
      "NO_TASKS_EXTRACTED",
    ]) {
      expect(formatPlanningError(tZh, { code, message: "raw" })).not.toBe("raw");
      expect(formatPlanningError(tEn, { code, message: "raw" })).not.toBe("raw");
    }
  });

  it("generates unique idempotency keys", () => {
    const a = makePlanningIdempotencyKey("t122");
    const b = makePlanningIdempotencyKey("t122");
    expect(a).toMatch(/^t122-/);
    expect(a).not.toBe(b);
  });
});

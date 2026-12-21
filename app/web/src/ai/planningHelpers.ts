import type { ApiError } from "../api/client";

export type PlanningTranslator = (
  id: string,
  params?: Record<string, string | number | Date>,
) => string;

export interface ProjectPlanDraftMeta {
  name: string;
  description: string;
  timezone: string;
  color?: string;
}

export interface ProjectPlanModuleItem {
  item_key: string;
  kind: string;
  label: string;
  selected: boolean;
}

export interface ProjectPlanListItem {
  item_key: string;
  name: string;
  selected: boolean;
}

export interface ProjectPlanTaskItem {
  item_key: string;
  title: string;
  list_key?: string | null;
  list_name?: string | null;
  assignee_uid?: string | null;
  priority?: string | null;
  selected: boolean;
}

export interface ProjectPlanAuthScope {
  initiator_uid?: string;
  initiator_role?: string;
  can_create_project?: boolean;
  notes?: string[];
}

export interface ProjectPlanDetail {
  project_plan_uid: string;
  plan_uid?: string | null;
  initiator_uid: string;
  idempotency_key: string;
  template_key: string;
  status: string;
  created_project_uid?: string | null;
  project_draft: ProjectPlanDraftMeta;
  modules_draft: ProjectPlanModuleItem[];
  lists_draft: ProjectPlanListItem[];
  tasks_draft: ProjectPlanTaskItem[];
  auth_scope?: ProjectPlanAuthScope | null;
  created_resources?: Record<string, unknown> | null;
}

export function countSelectedPlanItems(plan: ProjectPlanDetail | null | undefined): {
  modules: number;
  lists: number;
  tasks: number;
  total: number;
} {
  if (!plan) return { modules: 0, lists: 0, tasks: 0, total: 0 };
  const modules = (plan.modules_draft ?? []).filter((m) => m.selected).length;
  const lists = (plan.lists_draft ?? []).filter((l) => l.selected).length;
  const tasks = (plan.tasks_draft ?? []).filter((t) => t.selected).length;
  return { modules, lists, tasks, total: modules + lists + tasks };
}

export function projectPlanStatusLabel(t: PlanningTranslator, status: string): string {
  switch (status) {
    case "preview":
    case "draft":
    case "previewed":
      return t("ai.planning.status.preview");
    case "committed":
    case "succeeded":
      return t("ai.planning.status.committed");
    case "partial_failed":
      return t("ai.planning.status.partial_failed");
    case "canceled":
      return t("ai.planning.status.canceled");
    default:
      return status;
  }
}

export function formatPlanningError(t: PlanningTranslator, err: unknown): string {
  if (err && typeof err === "object") {
    const apiErr = err as Partial<ApiError>;
    switch (apiErr.code) {
      case "PROJECT_CREATE_FORBIDDEN":
        return t("ai.planning.error.create_forbidden");
      case "UNAUTHORIZED_ASSIGNEE":
        return t("ai.planning.error.unauthorized_assignee");
      case "EMPTY_PLAN_PROMPT":
        return t("ai.planning.error.empty_prompt");
      case "NO_TASKS_EXTRACTED":
        return t("ai.planning.error.no_tasks");
      default:
        break;
    }
    if (typeof apiErr.message === "string" && apiErr.message.trim()) {
      return apiErr.message;
    }
  }
  return err instanceof Error ? err.message : String(err);
}

export function makePlanningIdempotencyKey(prefix = "plan"): string {
  const rand = Math.random().toString(36).slice(2, 10);
  return `${prefix}-${Date.now()}-${rand}`;
}

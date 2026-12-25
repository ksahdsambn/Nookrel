import type { Locale } from "../i18n/index";

export type Translator = (
  id: string,
  params?: Record<string, string | number | Date>,
) => string;

export interface TaskListItem {
  list_uid: string;
  name: string;
  sort_order: number;
}

export interface MilestoneItem {
  milestone_uid: string;
  title: string;
  description: string;
  due_date: string | null;
  status: string;
}

export interface TaskTagItem {
  tag_uid: string;
  name: string;
  color: string;
}

export interface AssignableSubject {
  subject_uid: string;
  subject_kind: "human" | "agent";
  display_name: string;
  role: string;
}

export type TaskStatus = "todo" | "in_progress" | "blocked" | "done";
export type TaskPriority = "low" | "medium" | "high" | "urgent";

export interface TaskItem {
  task_uid: string;
  project_uid: string;
  list_uid: string | null;
  parent_task_uid: string | null;
  milestone_uid: string | null;
  title: string;
  description: string;
  status: TaskStatus;
  prior_status: string | null;
  blocked_reason: string;
  blocked_next_step: string;
  is_cancelled: boolean;
  priority: TaskPriority;
  assignee_uid: string | null;
  assignee_kind: "human" | "agent" | null;
  assignee_display_name: string | null;
  agent_exec_state: string | null;
  start_date: string | null;
  due_date: string | null;
  sort_order: number;
  watcher_uids: string[];
  tags: TaskTagItem[];
  subtask_count: number;
  completed_subtask_count: number;
  predecessor_uids: string[];
  incomplete_predecessor_uids: string[];
  has_incomplete_predecessors: boolean;
  version: number;
}

export interface RecurrenceSeriesItem {
  series_uid: string;
  title: string;
  frequency: string;
  interval_value: number;
  schedule_mode: string;
  next_due_date: string | null;
  status: string;
}

export interface TaskWorkspaceResponse {
  project_uid: string;
  project_status: string;
  my_role: string;
  lists: TaskListItem[];
  milestones: MilestoneItem[];
  tags: TaskTagItem[];
  assignables: AssignableSubject[];
  tasks: TaskItem[];
}

export interface QuickCreateTaskPayload {
  title: string;
  list_uid: string | null;
  assignee_uid: string | null;
  due_date: string | null;
  priority: TaskPriority;
  status?: TaskStatus;
}

export function todayIsoLocal(): string {
  const now = new Date();
  const y = now.getFullYear();
  const m = String(now.getMonth() + 1).padStart(2, "0");
  const d = String(now.getDate()).padStart(2, "0");
  return `${y}-${m}-${d}`;
}

export function isTaskOverdue(dueDate: string | null, status: TaskStatus, isCancelled: boolean): boolean {
  if (!dueDate || status === "done" || isCancelled) return false;
  const iso = dueDate.slice(0, 10);
  return iso < todayIsoLocal();
}

export function formatShortDueDate(
  dueDate: string | null,
  locale: Locale,
  t?: Translator,
): string {
  if (!dueDate) return "";
  const iso = dueDate.slice(0, 10);
  const today = todayIsoLocal();
  const relLabel = (key: string, offsetDays: number): string => {
    if (t) {
      const translated = t(key);
      if (translated && translated !== key) return translated;
    }
    try {
      return new Intl.RelativeTimeFormat(locale, { numeric: "auto" }).format(offsetDays, "day");
    } catch {
      return iso;
    }
  };
  if (iso === today) {
    return relLabel("tasks.ui.today", 0);
  }
  const [ty, tm, td] = today.split("-").map(Number);
  const [dy, dm, dd] = iso.split("-").map(Number);
  if (ty && tm && td && dy && dm && dd) {
    const tUtc = Date.UTC(ty, tm - 1, td);
    const dUtc = Date.UTC(dy, dm - 1, dd);
    const diffDays = Math.round((dUtc - tUtc) / 86_400_000);
    if (diffDays === 1) return relLabel("tasks.ui.tomorrow", 1);
    if (diffDays === -1) return relLabel("tasks.ui.yesterday", -1);
    if (dy === ty) {
      try {
        return new Intl.DateTimeFormat(locale, {
          month: "short",
          day: "numeric",
          timeZone: "UTC",
        }).format(new Date(Date.UTC(dy, dm - 1, dd)));
      } catch {
        return `${dm}/${dd}`;
      }
    }
  }
  return iso;
}

export function getAvatarInitials(name: string): string {
  const clean = name.trim();
  if (!clean) return "?";
  const firstChar = clean.charAt(0);
  // Check for CJK characters
  if (/[\u4e00-\u9fff]/.test(firstChar)) {
    return firstChar;
  }
  const parts = clean.split(/\s+/).filter(Boolean);
  const p0 = parts[0];
  const p1 = parts[1];
  if (p0 && p1) {
    return `${p0.charAt(0)}${p1.charAt(0)}`.toUpperCase();
  }
  return clean.slice(0, 2).toUpperCase();
}

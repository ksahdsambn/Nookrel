<script lang="ts">
  import { onMount, type Component } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";
  import type { Locale, MessageCatalog, MessageParams } from "../i18n/index";
  import { formatFeatureMessage, loadFeatureCatalog } from "../i18n/feature";
  import type { TaskLinkedRecordDto } from "../tables/types";
  import CommentThread from "../ui/CommentThread.svelte";
  import ViewStateBanner from "../ui/ViewStateBanner.svelte";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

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

  export interface TaskItem {
    task_uid: string;
    project_uid: string;
    list_uid: string | null;
    parent_task_uid: string | null;
    milestone_uid: string | null;
    title: string;
    description: string;
    status: "todo" | "in_progress" | "blocked" | "done";
    prior_status: string | null;
    blocked_reason: string;
    blocked_next_step: string;
    is_cancelled: boolean;
    priority: "low" | "medium" | "high" | "urgent";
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

  interface RecurrenceSeriesItem {
    series_uid: string;
    title: string;
    frequency: string;
    interval_value: number;
    schedule_mode: string;
    next_due_date: string | null;
    status: string;
  }

  interface TaskWorkspaceResponse {
    project_uid: string;
    project_status: string;
    my_role: string;
    lists: TaskListItem[];
    milestones: MilestoneItem[];
    tags: TaskTagItem[];
    assignables: AssignableSubject[];
    tasks: TaskItem[];
  }

  let {
    t,
    locale = "zh-CN",
    projectUid,
    initialTaskUid = null,
    onOpenRecord,
  }: {
    t: Translator;
    locale?: Locale;
    projectUid: string;
    initialTaskUid?: string | null;
    onOpenRecord?: (deepLink: string, fromTaskUid: string) => void;
  } = $props();

  let tablesCatalog = $state<MessageCatalog>({});
  const ftTables = (id: string, params?: MessageParams): string =>
    formatFeatureMessage(locale, tablesCatalog, t, id, params);

  $effect(() => {
    const loc = locale;
    void loadFeatureCatalog("tables", loc).then((cat) => {
      tablesCatalog = cat;
    });
  });

  // T068 Linked table records state
  let linkedRecords = $state<TaskLinkedRecordDto[]>([]);
  let loadingLinkedRecords = $state(false);
  let appliedInitialTaskUid = $state<string | null>(null);
  let linkedRecordsSeq = 0;

  async function loadLinkedRecords(taskUid: string): Promise<void> {
    const seq = ++linkedRecordsSeq;
    loadingLinkedRecords = true;
    try {
      const res = await apiRequest<{ links: TaskLinkedRecordDto[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}/record-links`,
      );
      if (seq !== linkedRecordsSeq) return;
      linkedRecords = Array.isArray(res.links) ? res.links : [];
    } catch {
      if (seq !== linkedRecordsSeq) return;
      linkedRecords = [];
    } finally {
      if (seq === linkedRecordsSeq) {
        loadingLinkedRecords = false;
      }
    }
  }

  function handleOpenLinkedRecord(link: TaskLinkedRecordDto): void {
    const target =
      link.deep_link ||
      `/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(link.table_uid)}/records/${encodeURIComponent(link.record_uid)}`;
    if (onOpenRecord && selectedTaskUid) {
      onOpenRecord(target, selectedTaskUid);
    }
  }

  let workspace = $state<TaskWorkspaceResponse | null>(null);
  let loading = $state(true);
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);
  let selectedListUid = $state<string>("all");
  let selectedTaskUid = $state<string | null>(null);

  // New list & milestone forms
  let newListName = $state("");
  let newMilestoneTitle = $state("");
  let newMilestoneDue = $state("");

  // New task form
  let newTitle = $state("");
  let newDesc = $state("");
  let newListForTask = $state("");
  let newMilestoneForTask = $state("");
  let newPriority = $state<"low" | "medium" | "high" | "urgent">("medium");
  let newAssigneeUid = $state("");
  let newWatcherUids = $state<string[]>([]);
  let newTagsInput = $state("");
  let newStartDate = $state("");
  let newDueDate = $state("");

  // Detail edit state
  let editTitle = $state("");
  let editDesc = $state("");
  let editListUid = $state("");
  let editMilestoneUid = $state("");
  let editPriority = $state<"low" | "medium" | "high" | "urgent">("medium");
  let editAssigneeUid = $state("");
  let editWatcherUids = $state<string[]>([]);
  let editTagsInput = $state("");
  let editStartDate = $state("");
  let editDueDate = $state("");
  let newSubtaskTitle = $state("");
  let blockReason = $state("");
  let blockNextStep = $state("");
  let selectedPredUid = $state("");
  let restoreWarnings = $state<string[]>([]);

  // T040 Batch selection & undo state
  let selectedTaskUids = $state<string[]>([]);
  let batchAssigneeUid = $state("");
  let batchDueDate = $state("");
  let batchTagName = $state("");
  let batchMoveListUid = $state("");
  let lastBatchUid = $state<string | null>(null);
  let lastBatchCount = $state(0);
  let lastUndoInfo = $state<{ restored: number; conflicted: number } | null>(null);

  // T041 Three views (list / board / calendar) & drag-drop state
  let viewMode = $state<"list" | "board" | "calendar">("list");
  let dispatchOpen = $state(false);
  let AgentDispatchComp = $state<Component<any> | null>(null);

  async function toggleAgentDispatch(): Promise<void> {
    dispatchOpen = !dispatchOpen;
    if (dispatchOpen && !AgentDispatchComp) {
      const mod = await import("./AgentDispatchPanel.svelte");
      AgentDispatchComp = mod.default;
    }
  }
  let draggedTaskUid = $state<string | null>(null);
  let calYear = $state(2026);
  let calMonth = $state(12); // 1..12

  // T042 Recurring tasks state
  let recurSeries = $state<RecurrenceSeriesItem[]>([]);
  let recurTitle = $state("");
  let recurFreq = $state<"daily" | "weekly" | "monthly" | "custom_days">("monthly");
  let recurInterval = $state(1);
  let recurMode = $state<"fixed_date" | "after_completion">("fixed_date");
  let recurFirstDue = $state("2026-01-31");
  let recurEditTitle = $state("");

  const boardStatuses = ["todo", "in_progress", "blocked", "done"] as const;

  const calendarDays = $derived.by(() => {
    const daysInMonth = new Date(Date.UTC(calYear, calMonth, 0)).getUTCDate();
    const mm = String(calMonth).padStart(2, "0");
    const out: string[] = [];
    for (let d = 1; d <= daysInMonth; d++) {
      out.push(`${calYear}-${mm}-${String(d).padStart(2, "0")}`);
    }
    return out;
  });

  const canWrite = $derived(
    workspace !== null &&
      workspace.project_status === "active" &&
      (workspace.my_role === "project_admin" || workspace.my_role === "editor"),
  );

  const visibleTopTasks = $derived.by(() => {
    if (!workspace) return [];
    return workspace.tasks.filter((item) => {
      if (item.parent_task_uid !== null) return false;
      if (selectedListUid === "all") return true;
      if (selectedListUid === "ungrouped") return item.list_uid === null;
      return item.list_uid === selectedListUid;
    });
  });

  const selectedTask = $derived.by(() => {
    if (!workspace || !selectedTaskUid) return null;
    return workspace.tasks.find((x) => x.task_uid === selectedTaskUid) ?? null;
  });

  const selectedSubtasks = $derived.by(() => {
    if (!workspace || !selectedTaskUid) return [];
    return workspace.tasks.filter((x) => x.parent_task_uid === selectedTaskUid);
  });

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      return t((err as ApiError).message_id);
    }
    return t("system.error.internal");
  }

  function parseTagNames(raw: string): string[] {
    return raw
      .split(",")
      .map((s) => s.trim())
      .filter((s) => s.length > 0);
  }

  function syncEditForm(task: TaskItem | null): void {
    if (!task) return;
    editTitle = task.title;
    editDesc = task.description;
    editListUid = task.list_uid ?? "";
    editMilestoneUid = task.milestone_uid ?? "";
    editPriority = task.priority;
    editAssigneeUid = task.assignee_uid ?? "";
    editWatcherUids = [...task.watcher_uids];
    editTagsInput = task.tags.map((tg) => tg.name).join(", ");
    editStartDate = task.start_date ?? "";
    editDueDate = task.due_date ?? "";
    blockReason = task.blocked_reason ?? "";
    blockNextStep = task.blocked_next_step ?? "";
  }

  function selectTask(task: TaskItem): void {
    selectedTaskUid = task.task_uid;
    syncEditForm(task);
    infoMsg = null;
    errorMsg = null;
    restoreWarnings = [];
  }

  function closeDetail(): void {
    selectedTaskUid = null;
  }

  $effect(() => {
    const tuid = selectedTaskUid;
    if (tuid) {
      void loadLinkedRecords(tuid);
    } else {
      linkedRecords = [];
      loadingLinkedRecords = false;
    }
  });

  $effect(() => {
    const targetUid = initialTaskUid;
    if (!targetUid || !workspace) return;
    if (appliedInitialTaskUid === targetUid) return;
    const found = workspace.tasks.find((x) => x.task_uid === targetUid);
    if (found) {
      appliedInitialTaskUid = targetUid;
      selectTask(found);
    }
  });

  function toggleNewWatcher(uid: string): void {
    if (newWatcherUids.includes(uid)) {
      newWatcherUids = newWatcherUids.filter((u) => u !== uid);
    } else {
      newWatcherUids = [...newWatcherUids, uid];
    }
  }

  function toggleEditWatcher(uid: string): void {
    if (editWatcherUids.includes(uid)) {
      editWatcherUids = editWatcherUids.filter((u) => u !== uid);
    } else {
      editWatcherUids = [...editWatcherUids, uid];
    }
  }

  async function loadWorkspace(): Promise<void> {
    loading = true;
    errorMsg = null;
    try {
      const [ws, rRes] = await Promise.all([
        apiRequest<TaskWorkspaceResponse>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/workspace`,
        ),
        apiRequest<{ series: RecurrenceSeriesItem[] }>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/recurrences`,
        ),
      ]);
      workspace = ws;
      recurSeries = rRes.series;
      const firstDue = ws.tasks.find((x) => x.due_date && x.due_date.length >= 7)?.due_date;
      if (firstDue && !selectedTaskUid) {
        const y = Number(firstDue.slice(0, 4));
        const m = Number(firstDue.slice(5, 7));
        if (y >= 2000 && m >= 1 && m <= 12) {
          calYear = y;
          calMonth = m;
        }
      }
      if (selectedTaskUid) {
        const refreshed = ws.tasks.find((x) => x.task_uid === selectedTaskUid) ?? null;
        if (refreshed) syncEditForm(refreshed);
        else selectedTaskUid = null;
      }
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      loading = false;
    }
  }

  async function handleCreateList(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (!newListName.trim()) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/task-lists`, {
        method: "POST",
        csrf: true,
        body: { name: newListName.trim() },
      });
      newListName = "";
      await loadWorkspace();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleCreateMilestone(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (!newMilestoneTitle.trim()) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/milestones`, {
        method: "POST",
        csrf: true,
        body: {
          title: newMilestoneTitle.trim(),
          due_date: newMilestoneDue || null,
        },
      });
      newMilestoneTitle = "";
      newMilestoneDue = "";
      await loadWorkspace();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleCreateTask(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (!newTitle.trim()) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const created = await apiRequest<TaskItem>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks`,
        {
          method: "POST",
          csrf: true,
          body: {
            title: newTitle.trim(),
            description: newDesc.trim(),
            list_uid: newListForTask || null,
            milestone_uid: newMilestoneForTask || null,
            priority: newPriority,
            assignee_uid: newAssigneeUid || null,
            watcher_uids: newWatcherUids,
            tag_names: parseTagNames(newTagsInput),
            start_date: newStartDate || null,
            due_date: newDueDate || null,
          },
        },
      );
      newTitle = "";
      newDesc = "";
      newTagsInput = "";
      newStartDate = "";
      newDueDate = "";
      newWatcherUids = [];
      await loadWorkspace();
      selectedTaskUid = created.task_uid;
      syncEditForm(created);
      infoMsg = t("task.item.saved");
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleSaveTask(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (!selectedTaskUid || !editTitle.trim()) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<TaskItem>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(selectedTaskUid)}`,
        {
          method: "POST",
          csrf: true,
          body: {
            title: editTitle.trim(),
            description: editDesc.trim(),
            list_uid: editListUid || null,
            milestone_uid: editMilestoneUid || null,
            priority: editPriority,
            assignee_uid: editAssigneeUid || null,
            watcher_uids: editWatcherUids,
            tag_names: parseTagNames(editTagsInput),
            start_date: editStartDate || null,
            due_date: editDueDate || null,
          },
        },
      );
      await loadWorkspace();
      infoMsg = t("task.item.saved");
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleAddSubtask(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (!selectedTaskUid || !newSubtaskTitle.trim()) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest<TaskItem>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks`,
        {
          method: "POST",
          csrf: true,
          body: {
            title: newSubtaskTitle.trim(),
            parent_task_uid: selectedTaskUid,
            list_uid: selectedTask?.list_uid ?? null,
          },
        },
      );
      newSubtaskTitle = "";
      await loadWorkspace();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleDeleteTask(): Promise<void> {
    if (!selectedTaskUid) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(selectedTaskUid)}/delete`,
        { method: "POST", csrf: true, body: {} },
      );
      selectedTaskUid = null;
      await loadWorkspace();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleStatusTransition(target: string): Promise<void> {
    if (!selectedTaskUid) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<TaskItem>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(selectedTaskUid)}/status`,
        {
          method: "POST",
          csrf: true,
          body: {
            status: target,
            blocked_reason: target === "blocked" ? blockReason : undefined,
            blocked_next_step: target === "blocked" ? blockNextStep : undefined,
          },
        },
      );
      await loadWorkspace();
      infoMsg = t("task.item.saved");
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleCancelTask(): Promise<void> {
    if (!selectedTaskUid) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<TaskItem>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(selectedTaskUid)}/cancel`,
        { method: "POST", csrf: true, body: {} },
      );
      await loadWorkspace();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleRestoreTask(): Promise<void> {
    if (!selectedTaskUid) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{ task: TaskItem; warnings: string[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(selectedTaskUid)}/restore`,
        { method: "POST", csrf: true, body: {} },
      );
      restoreWarnings = res.warnings;
      await loadWorkspace();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleAddDependency(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (!selectedTaskUid || !selectedPredUid) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest<TaskItem>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(selectedTaskUid)}/dependencies`,
        { method: "POST", csrf: true, body: { depends_on_task_uid: selectedPredUid } },
      );
      selectedPredUid = "";
      await loadWorkspace();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleRemoveDependency(predUid: string): Promise<void> {
    if (!selectedTaskUid) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest<TaskItem>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(selectedTaskUid)}/dependencies/remove`,
        { method: "POST", csrf: true, body: { depends_on_task_uid: predUid } },
      );
      await loadWorkspace();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  function taskTitleByUid(uid: string): string {
    return workspace?.tasks.find((x) => x.task_uid === uid)?.title ?? uid;
  }

  function listTaskCount(listUid: string | null): number {
    if (!workspace) return 0;
    return workspace.tasks.filter((x) => x.parent_task_uid === null && x.list_uid === listUid).length;
  }

  function toggleSelectTask(uid: string): void {
    if (selectedTaskUids.includes(uid)) {
      selectedTaskUids = selectedTaskUids.filter((x) => x !== uid);
    } else {
      selectedTaskUids = [...selectedTaskUids, uid];
    }
  }

  function toggleSelectAllVisible(): void {
    const visible = visibleTopTasks.map((x) => x.task_uid);
    const allSelected = visible.length > 0 && visible.every((u) => selectedTaskUids.includes(u));
    if (allSelected) {
      selectedTaskUids = selectedTaskUids.filter((u) => !visible.includes(u));
    } else {
      selectedTaskUids = Array.from(new Set([...selectedTaskUids, ...visible]));
    }
  }

  async function runBatchOp(op: "assign" | "reschedule" | "add_tag" | "move_list" | "complete"): Promise<void> {
    if (selectedTaskUids.length === 0) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    lastUndoInfo = null;
    try {
      const res = await apiRequest<{ batch_uid: string; updated_count: number }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/batch`,
        {
          method: "POST",
          csrf: true,
          body: {
            task_uids: selectedTaskUids,
            op,
            assignee_uid: op === "assign" ? batchAssigneeUid || null : undefined,
            due_date: op === "reschedule" ? batchDueDate || null : undefined,
            tag_name: op === "add_tag" ? batchTagName.trim() : undefined,
            list_uid: op === "move_list" ? batchMoveListUid || null : undefined,
          },
        },
      );
      lastBatchUid = res.batch_uid;
      lastBatchCount = res.updated_count;
      selectedTaskUids = [];
      await loadWorkspace();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleUndoBatch(): Promise<void> {
    if (!lastBatchUid) return;
    busy = true;
    errorMsg = null;
    try {
      const res = await apiRequest<{ restored_count: number; conflicted_count: number }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/batch/${encodeURIComponent(lastBatchUid)}/undo`,
        { method: "POST", csrf: true, body: {} },
      );
      lastUndoInfo = { restored: res.restored_count, conflicted: res.conflicted_count };
      lastBatchUid = null;
      await loadWorkspace();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  function shiftCalendarMonth(delta: number): void {
    let m = calMonth + delta;
    let y = calYear;
    if (m < 1) {
      m = 12;
      y -= 1;
    } else if (m > 12) {
      m = 1;
      y += 1;
    }
    calYear = y;
    calMonth = m;
  }

  function handleTaskDragStart(e: DragEvent, taskUid: string): void {
    if (!canWrite) return;
    draggedTaskUid = taskUid;
    e.dataTransfer?.setData("text/plain", taskUid);
  }

  function handleAllowDrop(e: DragEvent): void {
    if (!canWrite) return;
    e.preventDefault();
  }

  async function handleBoardDrop(e: DragEvent, targetStatus: "todo" | "in_progress" | "blocked" | "done"): Promise<void> {
    e.preventDefault();
    if (!canWrite || !workspace) return;
    const tuid = e.dataTransfer?.getData("text/plain") || draggedTaskUid;
    draggedTaskUid = null;
    if (!tuid) return;
    const orig = workspace.tasks.find((x) => x.task_uid === tuid);
    if (!orig || orig.status === targetStatus) return;

    const prevStatus = orig.status;
    workspace = {
      ...workspace,
      tasks: workspace.tasks.map((x) => (x.task_uid === tuid ? { ...x, status: targetStatus } : x)),
    };
    errorMsg = null;
    try {
      await apiRequest<TaskItem>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(tuid)}/status`,
        {
          method: "POST",
          csrf: true,
          body: { status: targetStatus },
        },
      );
      await loadWorkspace();
    } catch (err) {
      // Revert optimistic move on failure!
      if (workspace) {
        workspace = {
          ...workspace,
          tasks: workspace.tasks.map((x) => (x.task_uid === tuid ? { ...x, status: prevStatus } : x)),
        };
      }
      errorMsg = `${t("task.drag.reverted")}: ${formatErr(err)}`;
    }
  }

  async function handleCalendarDrop(e: DragEvent, targetDateIso: string | null): Promise<void> {
    e.preventDefault();
    if (!canWrite || !workspace) return;
    const tuid = e.dataTransfer?.getData("text/plain") || draggedTaskUid;
    draggedTaskUid = null;
    if (!tuid) return;
    const orig = workspace.tasks.find((x) => x.task_uid === tuid);
    if (!orig || orig.due_date === targetDateIso) return;

    const prevDue = orig.due_date;
    workspace = {
      ...workspace,
      tasks: workspace.tasks.map((x) => (x.task_uid === tuid ? { ...x, due_date: targetDateIso } : x)),
    };
    errorMsg = null;
    try {
      await apiRequest<TaskItem>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(tuid)}`,
        {
          method: "POST",
          csrf: true,
          body: { due_date: targetDateIso },
        },
      );
      await loadWorkspace();
    } catch (err) {
      // Revert optimistic reschedule on failure!
      if (workspace) {
        workspace = {
          ...workspace,
          tasks: workspace.tasks.map((x) => (x.task_uid === tuid ? { ...x, due_date: prevDue } : x)),
        };
      }
      errorMsg = `${t("task.drag.reverted")}: ${formatErr(err)}`;
    }
  }

  async function handleCreateRecurrence(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (!recurTitle.trim() || !recurFirstDue) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/recurrences`, {
        method: "POST",
        csrf: true,
        body: {
          title: recurTitle.trim(),
          frequency: recurFreq,
          interval_value: Number(recurInterval) || 1,
          schedule_mode: recurMode,
          first_due_date: recurFirstDue,
        },
      });
      recurTitle = "";
      await loadWorkspace();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleSkipRecurrence(seriesUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/recurrences/${encodeURIComponent(seriesUid)}/skip`,
        { method: "POST", csrf: true, body: {} },
      );
      await loadWorkspace();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleEditFollowing(seriesUid: string): Promise<void> {
    if (!recurEditTitle.trim()) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/recurrences/${encodeURIComponent(seriesUid)}`,
        { method: "POST", csrf: true, body: { title: recurEditTitle.trim() } },
      );
      recurEditTitle = "";
      await loadWorkspace();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleEndRecurrence(seriesUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/recurrences/${encodeURIComponent(seriesUid)}/end`,
        { method: "POST", csrf: true, body: {} },
      );
      await loadWorkspace();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  function subjectLabel(s: AssignableSubject): string {
    const kind = s.subject_kind === "agent" ? t("task.item.kind_agent") : t("task.item.kind_human");
    return `${s.display_name} (${kind})`;
  }

  onMount(() => {
    void loadWorkspace();
  });
</script>

{#if loading}
  <ViewStateBanner {t} state="loading" />
{:else if !workspace}
  <ViewStateBanner {t} state="error" detail={errorMsg} onRetry={() => void loadWorkspace()} />
{:else}
  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="tasks-error">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="tasks-info">{infoMsg}</div>
  {/if}

  <div class="nk-row" style="margin-bottom: 0.75rem;" data-testid="task-view-switcher">
    <button
      type="button"
      class="nk-button"
      aria-pressed={viewMode === "list"}
      data-testid="view-tab-list"
      onclick={() => (viewMode = "list")}
    >
      {t("task.view.list")}
    </button>
    <button
      type="button"
      class="nk-button"
      aria-pressed={viewMode === "board"}
      data-testid="view-tab-board"
      onclick={() => (viewMode = "board")}
    >
      {t("task.view.board")}
    </button>
    <button
      type="button"
      class="nk-button"
      aria-pressed={viewMode === "calendar"}
      data-testid="view-tab-calendar"
      onclick={() => (viewMode = "calendar")}
    >
      {t("task.view.calendar")}
    </button>
    <button
      type="button"
      class="nk-button"
      aria-pressed={dispatchOpen}
      data-testid="open-agent-dispatch-btn"
      onclick={() => void toggleAgentDispatch()}
    >
      {t("tasks.dispatch.open_btn")}
    </button>
  </div>

  {#if dispatchOpen}
    {#if AgentDispatchComp}
      <AgentDispatchComp
        {t}
        {locale}
        {projectUid}
        {canWrite}
        assignables={workspace.assignables}
        onDispatched={() => void loadWorkspace()}
      />
    {:else}
      <p class="nk-muted">{t("ui.state.loading")}</p>
    {/if}
  {/if}

  <div class="nk-grid-2" data-testid="tasks-workspace">
    <div>
      <section class="nk-card">
        <h2>{t("task.list.heading")}</h2>
        <div class="nk-row" style="margin-bottom: 0.75rem;">
          <button
            type="button"
            class="nk-button"
            aria-pressed={selectedListUid === "all"}
            data-testid="filter-list-all"
            onclick={() => (selectedListUid = "all")}
          >
            {t("task.list.all")}
          </button>
          <button
            type="button"
            class="nk-button"
            aria-pressed={selectedListUid === "ungrouped"}
            data-testid="filter-list-ungrouped"
            onclick={() => (selectedListUid = "ungrouped")}
          >
            {t("task.list.ungrouped")}
          </button>
          {#each workspace.lists as lst (lst.list_uid)}
            <button
              type="button"
              class="nk-button"
              aria-pressed={selectedListUid === lst.list_uid}
              data-testid={`filter-list-${lst.list_uid}`}
              onclick={() => (selectedListUid = lst.list_uid)}
            >
              {lst.name} ({listTaskCount(lst.list_uid)})
            </button>
          {/each}
        </div>
        {#if canWrite}
          <form class="nk-row" onsubmit={handleCreateList} data-testid="create-list-form">
            <input
              class="nk-input"
              style="max-width: 14rem;"
              type="text"
              aria-label={t("task.list.new_placeholder")}
              placeholder={t("task.list.new_placeholder")}
              data-testid="new-list-name"
              bind:value={newListName}
            />
            <button type="submit" class="nk-button" disabled={busy} data-testid="create-list-btn">
              {t("task.list.create")}
            </button>
          </form>
        {/if}
      </section>

      <section class="nk-card">
        <h2>{t("task.milestone.heading")}</h2>
        {#if workspace.milestones.length > 0}
          <ul class="nk-list" data-testid="milestones-list">
            {#each workspace.milestones as ms (ms.milestone_uid)}
              <li class="nk-list-item">
                <span>{ms.title}</span>
                {#if ms.due_date}
                  <span class="nk-muted">{ms.due_date}</span>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
        {#if canWrite}
          <form class="nk-row" onsubmit={handleCreateMilestone} data-testid="create-milestone-form">
            <input
              class="nk-input"
              style="max-width: 13rem;"
              type="text"
              aria-label={t("task.milestone.new_placeholder")}
              placeholder={t("task.milestone.new_placeholder")}
              data-testid="new-milestone-title"
              bind:value={newMilestoneTitle}
            />
            <input
              class="nk-input"
              style="max-width: 10rem;"
              type="date"
              aria-label={t("task.item.due_date")}
              data-testid="new-milestone-due"
              bind:value={newMilestoneDue}
            />
            <button type="submit" class="nk-button" disabled={busy} data-testid="create-milestone-btn">
              {t("task.milestone.create")}
            </button>
          </form>
        {/if}
      </section>

      <section class="nk-card" data-testid="recurrence-panel">
        <h2>{t("task.recur.heading")}</h2>
        {#if canWrite}
          <form class="nk-row" style="margin-bottom: 0.75rem;" onsubmit={handleCreateRecurrence} data-testid="create-recur-form">
            <input
              class="nk-input"
              style="max-width: 12rem;"
              type="text"
              aria-label={t("task.item.title")}
              placeholder={t("task.item.title")}
              data-testid="recur-title-input"
              bind:value={recurTitle}
            />
            <select class="nk-input" style="max-width: 9rem;" aria-label={t("task.recur.heading")} data-testid="recur-freq-select" bind:value={recurFreq}>
              <option value="daily">{t("task.recur.daily")}</option>
              <option value="weekly">{t("task.recur.weekly")}</option>
              <option value="monthly">{t("task.recur.monthly")}</option>
              <option value="custom_days">{t("task.recur.custom_days")}</option>
            </select>
            <input
              class="nk-input"
              style="max-width: 5rem;"
              type="number"
              min="1"
              aria-label={t("task.recur.interval")}
              data-testid="recur-interval-input"
              bind:value={recurInterval}
            />
            <select class="nk-input" style="max-width: 10rem;" aria-label={t("task.recur.fixed_date")} data-testid="recur-mode-select" bind:value={recurMode}>
              <option value="fixed_date">{t("task.recur.fixed_date")}</option>
              <option value="after_completion">{t("task.recur.after_completion")}</option>
            </select>
            <input
              class="nk-input"
              style="max-width: 10rem;"
              type="date"
              aria-label={t("task.item.due_date")}
              data-testid="recur-first-due"
              bind:value={recurFirstDue}
            />
            <button type="submit" class="nk-button" disabled={busy} data-testid="recur-create-btn">
              {t("task.recur.create")}
            </button>
          </form>
        {/if}

        {#if recurSeries.length > 0}
          <ul class="nk-list" data-testid="recur-list">
            {#each recurSeries as s (s.series_uid)}
              <li class="nk-list-item" data-testid={`recur-row-${s.series_uid}`}>
                <div>
                  <strong>{s.title}</strong>
                  <span class="nk-muted">
                    {t(`task.recur.${s.frequency}`)} / {t(`task.recur.${s.schedule_mode}`)}
                  </span>
                  {#if s.status === "ended"}
                    <span class="nk-badge" data-testid={`recur-ended-${s.series_uid}`}>{t("task.recur.ended")}</span>
                  {:else if s.next_due_date}
                    <span class="nk-badge" data-testid={`recur-next-${s.series_uid}`}>
                      {t("task.recur.next_due")}: {s.next_due_date}
                    </span>
                  {/if}
                </div>
                {#if canWrite && s.status === "active"}
                  <div class="nk-row" style="margin-top: 0.35rem;">
                    <button type="button" class="nk-button" disabled={busy} data-testid={`recur-skip-${s.series_uid}`} onclick={() => void handleSkipRecurrence(s.series_uid)}>
                      {t("task.recur.skip_once")}
                    </button>
                    <input
                      class="nk-input"
                      style="max-width: 11rem;"
                      type="text"
                      aria-label={t("task.recur.edit_following")}
                      placeholder={t("task.recur.edit_following")}
                      data-testid={`recur-edit-input-${s.series_uid}`}
                      bind:value={recurEditTitle}
                    />
                    <button type="button" class="nk-button" disabled={busy} data-testid={`recur-edit-btn-${s.series_uid}`} onclick={() => void handleEditFollowing(s.series_uid)}>
                      {t("task.recur.edit_following")}
                    </button>
                    <button type="button" class="nk-button nk-button-danger" disabled={busy} data-testid={`recur-end-${s.series_uid}`} onclick={() => void handleEndRecurrence(s.series_uid)}>
                      {t("task.recur.end_series")}
                    </button>
                  </div>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      {#if canWrite}
        <section class="nk-card">
          <h2>{t("task.item.create")}</h2>
          <form onsubmit={handleCreateTask} data-testid="create-task-form">
            <div class="nk-field">
              <label for="new-task-title">{t("task.item.title")}</label>
              <input id="new-task-title" class="nk-input" type="text" required data-testid="new-task-title" bind:value={newTitle} />
            </div>
            <div class="nk-field">
              <label for="new-task-desc">{t("task.item.description")}</label>
              <textarea id="new-task-desc" class="nk-input" rows="2" data-testid="new-task-desc" bind:value={newDesc}></textarea>
            </div>
            <div class="nk-row">
              <div class="nk-field">
                <label for="new-task-list">{t("task.list.heading")}</label>
                <select id="new-task-list" class="nk-input" data-testid="new-task-list" bind:value={newListForTask}>
                  <option value="">{t("task.list.ungrouped")}</option>
                  {#each workspace.lists as lst (lst.list_uid)}
                    <option value={lst.list_uid}>{lst.name}</option>
                  {/each}
                </select>
              </div>
              <div class="nk-field">
                <label for="new-task-ms">{t("task.milestone.heading")}</label>
                <select id="new-task-ms" class="nk-input" data-testid="new-task-milestone" bind:value={newMilestoneForTask}>
                  <option value="">{t("task.milestone.none")}</option>
                  {#each workspace.milestones as ms (ms.milestone_uid)}
                    <option value={ms.milestone_uid}>{ms.title}</option>
                  {/each}
                </select>
              </div>
              <div class="nk-field">
                <label for="new-task-prio">{t("task.item.priority")}</label>
                <select id="new-task-prio" class="nk-input" data-testid="new-task-priority" bind:value={newPriority}>
                  <option value="low">{t("task.priority.low")}</option>
                  <option value="medium">{t("task.priority.medium")}</option>
                  <option value="high">{t("task.priority.high")}</option>
                  <option value="urgent">{t("task.priority.urgent")}</option>
                </select>
              </div>
            </div>
            <div class="nk-row">
              <div class="nk-field">
                <label for="new-task-assignee">{t("task.item.assignee")}</label>
                <select id="new-task-assignee" class="nk-input" data-testid="new-task-assignee" bind:value={newAssigneeUid}>
                  <option value="">{t("task.item.unassigned")}</option>
                  {#each workspace.assignables as subj (subj.subject_uid)}
                    <option value={subj.subject_uid}>{subjectLabel(subj)}</option>
                  {/each}
                </select>
              </div>
              <div class="nk-field">
                <label for="new-task-start">{t("task.item.start_date")}</label>
                <input id="new-task-start" class="nk-input" type="date" data-testid="new-task-start" bind:value={newStartDate} />
              </div>
              <div class="nk-field">
                <label for="new-task-due">{t("task.item.due_date")}</label>
                <input id="new-task-due" class="nk-input" type="date" data-testid="new-task-due" bind:value={newDueDate} />
              </div>
            </div>
            <div class="nk-field">
              <label for="new-task-tags">{t("task.item.tags")}</label>
              <input id="new-task-tags" class="nk-input" type="text" data-testid="new-task-tags" bind:value={newTagsInput} />
            </div>
            <fieldset class="nk-field" style="border: none; padding: 0;">
              <legend>{t("task.item.watchers")}</legend>
              <div class="nk-row">
                {#each workspace.assignables as subj (subj.subject_uid)}
                  <label class="nk-row">
                    <input
                      type="checkbox"
                      checked={newWatcherUids.includes(subj.subject_uid)}
                      onchange={() => toggleNewWatcher(subj.subject_uid)}
                    />
                    <span>{subj.display_name}</span>
                  </label>
                {/each}
              </div>
            </fieldset>
            <button type="submit" class="nk-button nk-button-primary" disabled={busy} data-testid="create-task-btn">
              {t("task.item.create")}
            </button>
          </form>
        </section>
      {/if}

      {#if viewMode === "list"}
      <section class="nk-card">
        {#if lastBatchUid}
          <div class="nk-alert-success nk-row" role="status" data-testid="batch-undo-banner">
            <span>{t("task.batch.done_summary", { count: lastBatchCount })}</span>
            <button type="button" class="nk-button" disabled={busy} data-testid="batch-undo-btn" onclick={() => void handleUndoBatch()}>
              {t("task.batch.undo")}
            </button>
          </div>
        {/if}
        {#if lastUndoInfo}
          <div class="nk-alert-success" role="status" data-testid="batch-undo-result">
            {t("task.batch.undo_summary", { restored: lastUndoInfo.restored, conflicted: lastUndoInfo.conflicted })}
          </div>
        {/if}

        {#if canWrite && visibleTopTasks.length > 0}
          <div class="nk-row" style="margin-bottom: 0.5rem;" data-testid="batch-select-bar">
            <button type="button" class="nk-button" data-testid="batch-select-all" onclick={toggleSelectAllVisible}>
              {t("task.batch.select_all")}
            </button>
            {#if selectedTaskUids.length > 0}
              <span class="nk-muted" data-testid="batch-selected-count">
                {t("task.batch.selected", { count: selectedTaskUids.length })}
              </span>
            {/if}
          </div>
        {/if}

        {#if canWrite && selectedTaskUids.length > 0}
          <div class="nk-card" style="margin-bottom: 0.75rem;" data-testid="batch-toolbar">
            <div class="nk-row">
              <select class="nk-input" style="max-width: 11rem;" aria-label={t("task.batch.move")} data-testid="batch-move-select" bind:value={batchMoveListUid}>
                <option value="">{t("task.list.ungrouped")}</option>
                {#each workspace.lists as lst (lst.list_uid)}
                  <option value={lst.list_uid}>{lst.name}</option>
                {/each}
              </select>
              <button type="button" class="nk-button" disabled={busy} data-testid="batch-move-btn" onclick={() => void runBatchOp("move_list")}>
                {t("task.batch.move")}
              </button>

              <select class="nk-input" style="max-width: 11rem;" aria-label={t("task.batch.assign")} data-testid="batch-assign-select" bind:value={batchAssigneeUid}>
                <option value="">{t("task.item.unassigned")}</option>
                {#each workspace.assignables as subj (subj.subject_uid)}
                  <option value={subj.subject_uid}>{subjectLabel(subj)}</option>
                {/each}
              </select>
              <button type="button" class="nk-button" disabled={busy} data-testid="batch-assign-btn" onclick={() => void runBatchOp("assign")}>
                {t("task.batch.assign")}
              </button>

              <input class="nk-input" style="max-width: 10rem;" type="date" aria-label={t("task.batch.reschedule")} data-testid="batch-due-input" bind:value={batchDueDate} />
              <button type="button" class="nk-button" disabled={busy} data-testid="batch-reschedule-btn" onclick={() => void runBatchOp("reschedule")}>
                {t("task.batch.reschedule")}
              </button>

              <input class="nk-input" style="max-width: 9rem;" type="text" aria-label={t("task.batch.tag")} placeholder={t("task.batch.tag")} data-testid="batch-tag-input" bind:value={batchTagName} />
              <button type="button" class="nk-button" disabled={busy} data-testid="batch-tag-btn" onclick={() => void runBatchOp("add_tag")}>
                {t("task.batch.tag")}
              </button>

              <button type="button" class="nk-button nk-button-primary" disabled={busy} data-testid="batch-complete-btn" onclick={() => void runBatchOp("complete")}>
                {t("task.batch.complete")}
              </button>
            </div>
          </div>
        {/if}

        {#if visibleTopTasks.length === 0}
          <ViewStateBanner {t} state="empty" />
        {:else}
          <ul class="nk-list" data-testid="tasks-list">
            {#each visibleTopTasks as item (item.task_uid)}
              <li class="nk-list-item" data-testid={`task-row-${item.task_uid}`}>
                <div class="nk-row">
                  {#if canWrite}
                    <input
                      type="checkbox"
                      aria-label={item.title}
                      checked={selectedTaskUids.includes(item.task_uid)}
                      data-testid={`select-task-${item.task_uid}`}
                      onchange={() => toggleSelectTask(item.task_uid)}
                    />
                  {/if}
                  <div>
                    <button
                      type="button"
                      class="nk-link-btn"
                      data-testid={`open-task-${item.task_uid}`}
                      onclick={() => selectTask(item)}
                    >
                      <strong>{item.title}</strong>
                    </button>
                  <div class="nk-row nk-muted">
                    <span>{t(`task.status.${item.status}`)}</span>
                    {#if item.is_cancelled}
                      <span class="nk-badge">{t("task.status.cancelled")}</span>
                    {/if}
                    <span>{t(`task.priority.${item.priority}`)}</span>
                    {#if item.assignee_display_name}
                      <span data-testid={`task-assignee-${item.task_uid}`}>{item.assignee_display_name}</span>
                    {/if}
                    {#if item.agent_exec_state === "awaiting_claim"}
                      <span class="nk-badge" data-testid={`task-agent-badge-${item.task_uid}`}>
                        {t("task.item.agent_awaiting")}
                      </span>
                    {/if}
                    {#if item.due_date}
                      <span>{item.due_date}</span>
                    {/if}
                    {#if item.subtask_count > 0}
                      <span>{t("task.item.subtasks")}: {item.subtask_count}</span>
                    {/if}
                  </div>
                  </div>
                </div>
              </li>
            {/each}
          </ul>
        {/if}
      </section>
      {:else if viewMode === "board"}
      <section class="nk-card" data-testid="tasks-board-view">
        <div class="nk-grid-2" style="gap: 0.75rem;">
          {#each boardStatuses as colStatus (colStatus)}
            {@const colTasks = visibleTopTasks.filter((x) => x.status === colStatus)}
            <div
              class="nk-card"
              style="margin: 0; min-height: 8rem;"
              role="region"
              aria-label={t(`task.status.${colStatus}`)}
              data-testid={`board-col-${colStatus}`}
              ondragover={handleAllowDrop}
              ondrop={(e) => void handleBoardDrop(e, colStatus)}
            >
              <h3>{t(`task.status.${colStatus}`)} ({colTasks.length})</h3>
              <ul class="nk-list">
                {#each colTasks as item (item.task_uid)}
                  <li
                    class="nk-list-item"
                    draggable={canWrite}
                    data-testid={`board-card-${item.task_uid}`}
                    ondragstart={(e) => handleTaskDragStart(e, item.task_uid)}
                  >
                    <button type="button" class="nk-link-btn" onclick={() => selectTask(item)}>
                      <strong>{item.title}</strong>
                    </button>
                    {#if item.due_date}
                      <span class="nk-muted">{item.due_date}</span>
                    {/if}
                  </li>
                {/each}
              </ul>
            </div>
          {/each}
        </div>
      </section>
      {:else}
      <section class="nk-card" data-testid="tasks-calendar-view">
        <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
          <button type="button" class="nk-button" data-testid="cal-prev-month" onclick={() => shiftCalendarMonth(-1)}>
            {t("task.calendar.prev_month")}
          </button>
          <strong data-testid="cal-month-label">{calYear}-{String(calMonth).padStart(2, "0")}</strong>
          <button type="button" class="nk-button" data-testid="cal-next-month" onclick={() => shiftCalendarMonth(1)}>
            {t("task.calendar.next_month")}
          </button>
        </div>

        <div style="display: grid; grid-template-columns: repeat(7, minmax(0, 1fr)); gap: 0.35rem;">
          {#each calendarDays as dayIso (dayIso)}
            {@const dayTasks = visibleTopTasks.filter((x) => x.due_date?.slice(0, 10) === dayIso)}
            <div
              class="nk-card"
              style="margin: 0; padding: 0.35rem; min-height: 3.5rem;"
              role="region"
              aria-label={dayIso}
              data-testid={`cal-cell-${dayIso}`}
              ondragover={handleAllowDrop}
              ondrop={(e) => void handleCalendarDrop(e, dayIso)}
            >
              <div class="nk-muted" style="font-size: 0.75rem;">{dayIso.slice(8)}</div>
              {#each dayTasks as item (item.task_uid)}
                <button
                  type="button"
                  class="nk-badge nk-link-btn"
                  style="display: block; margin-top: 0.25rem;"
                  draggable={canWrite}
                  data-testid={`cal-task-${item.task_uid}`}
                  ondragstart={(e) => handleTaskDragStart(e, item.task_uid)}
                  onclick={() => selectTask(item)}
                >
                  {item.title}
                </button>
              {/each}
            </div>
          {/each}
        </div>

        <div
          class="nk-card"
          style="margin-top: 0.75rem;"
          role="region"
          aria-label={t("task.calendar.unscheduled")}
          data-testid="cal-unscheduled"
          ondragover={handleAllowDrop}
          ondrop={(e) => void handleCalendarDrop(e, null)}
        >
          <h3>{t("task.calendar.unscheduled")}</h3>
          {#each visibleTopTasks.filter((x) => !x.due_date) as item (item.task_uid)}
            <button
              type="button"
              class="nk-badge nk-link-btn"
              style="display: inline-block; margin-right: 0.25rem;"
              draggable={canWrite}
              data-testid={`cal-task-${item.task_uid}`}
              ondragstart={(e) => handleTaskDragStart(e, item.task_uid)}
              onclick={() => selectTask(item)}
            >
              {item.title}
            </button>
          {/each}
        </div>
      </section>
      {/if}
    </div>

    {#if selectedTask}
      <aside class="nk-card" data-testid="task-detail-panel">
        <div class="nk-row" style="justify-content: space-between;">
          <h2>{selectedTask.title}</h2>
          <button type="button" class="nk-button" onclick={closeDetail}>{t("task.item.close_detail")}</button>
        </div>

        <div class="nk-row" style="margin-bottom: 0.5rem;" data-testid="task-state-bar">
          <span class="nk-badge" data-testid="task-detail-status">{t(`task.status.${selectedTask.status}`)}</span>
          {#if selectedTask.is_cancelled}
            <span class="nk-badge" data-testid="task-detail-cancelled">{t("task.status.cancelled")}</span>
          {/if}
          {#if canWrite}
            {#if !selectedTask.is_cancelled}
              {#if selectedTask.status === "todo"}
                <button type="button" class="nk-button" disabled={busy} data-testid="btn-start-task" onclick={() => void handleStatusTransition("in_progress")}>
                  {t("task.action.start")}
                </button>
              {/if}
              {#if selectedTask.status === "blocked"}
                <button type="button" class="nk-button nk-button-primary" disabled={busy} data-testid="btn-unblock-task" onclick={() => void handleStatusTransition("unblock")}>
                  {t("task.action.unblock")}
                </button>
              {:else if selectedTask.status !== "done"}
                <button type="button" class="nk-button" disabled={busy} data-testid="btn-complete-task" onclick={() => void handleStatusTransition("done")}>
                  {t("task.action.complete")}
                </button>
              {:else}
                <button type="button" class="nk-button" disabled={busy} data-testid="btn-reopen-task" onclick={() => void handleStatusTransition("reopen")}>
                  {t("task.action.reopen")}
                </button>
              {/if}
              <button type="button" class="nk-button" disabled={busy} data-testid="btn-cancel-task" onclick={() => void handleCancelTask()}>
                {t("task.action.cancel")}
              </button>
            {:else}
              <button type="button" class="nk-button nk-button-primary" disabled={busy} data-testid="btn-restore-task" onclick={() => void handleRestoreTask()}>
                {t("task.action.restore")}
              </button>
            {/if}
          {/if}
        </div>

        {#if selectedTask.has_incomplete_predecessors}
          <div class="nk-alert-error" role="status" data-testid="incomplete-pred-warning">
            {t("task.deps.incomplete_warn")}
          </div>
        {/if}

        {#if restoreWarnings.length > 0}
          <div class="nk-alert-error" role="status" data-testid="restore-warnings">
            {#each restoreWarnings as warn (warn)}
              <div>
                {warn === "assignee_invalid_cleared" ? t("task.restore.warn_assignee") : t("task.restore.warn_overdue")}
              </div>
            {/each}
          </div>
        {/if}

        {#if canWrite && !selectedTask.is_cancelled && selectedTask.status !== "blocked"}
          <div class="nk-card" style="margin: 0.5rem 0;" data-testid="block-controls">
            <div class="nk-row">
              <input
                class="nk-input"
                type="text"
                aria-label={t("task.block.reason")}
                placeholder={t("task.block.reason")}
                data-testid="block-reason-input"
                bind:value={blockReason}
              />
              <input
                class="nk-input"
                type="text"
                aria-label={t("task.block.next_step")}
                placeholder={t("task.block.next_step")}
                data-testid="block-next-step-input"
                bind:value={blockNextStep}
              />
              <button type="button" class="nk-button" disabled={busy} data-testid="btn-block-task" onclick={() => void handleStatusTransition("blocked")}>
                {t("task.action.block")}
              </button>
            </div>
          </div>
        {:else if selectedTask.status === "blocked"}
          <p class="nk-muted" data-testid="blocked-detail-text">
            {t("task.block.reason")}: {selectedTask.blocked_reason} | {t("task.block.next_step")}: {selectedTask.blocked_next_step}
          </p>
        {/if}

        <form onsubmit={handleSaveTask} data-testid="edit-task-form">
          <div class="nk-field">
            <label for="edit-task-title">{t("task.item.title")}</label>
            <input id="edit-task-title" class="nk-input" type="text" disabled={!canWrite} data-testid="edit-task-title" bind:value={editTitle} />
          </div>
          <div class="nk-field">
            <label for="edit-task-desc">{t("task.item.description")}</label>
            <textarea id="edit-task-desc" class="nk-input" rows="3" disabled={!canWrite} data-testid="edit-task-desc" bind:value={editDesc}></textarea>
          </div>
          <div class="nk-row">
            <div class="nk-field">
              <label for="edit-task-list">{t("task.list.heading")}</label>
              <select id="edit-task-list" class="nk-input" disabled={!canWrite} data-testid="edit-task-list" bind:value={editListUid}>
                <option value="">{t("task.list.ungrouped")}</option>
                {#each workspace.lists as lst (lst.list_uid)}
                  <option value={lst.list_uid}>{lst.name}</option>
                {/each}
              </select>
            </div>
            <div class="nk-field">
              <label for="edit-task-ms">{t("task.milestone.heading")}</label>
              <select id="edit-task-ms" class="nk-input" disabled={!canWrite} data-testid="edit-task-milestone" bind:value={editMilestoneUid}>
                <option value="">{t("task.milestone.none")}</option>
                {#each workspace.milestones as ms (ms.milestone_uid)}
                  <option value={ms.milestone_uid}>{ms.title}</option>
                {/each}
              </select>
            </div>
            <div class="nk-field">
              <label for="edit-task-prio">{t("task.item.priority")}</label>
              <select id="edit-task-prio" class="nk-input" disabled={!canWrite} data-testid="edit-task-priority" bind:value={editPriority}>
                <option value="low">{t("task.priority.low")}</option>
                <option value="medium">{t("task.priority.medium")}</option>
                <option value="high">{t("task.priority.high")}</option>
                <option value="urgent">{t("task.priority.urgent")}</option>
              </select>
            </div>
          </div>
          <div class="nk-row">
            <div class="nk-field">
              <label for="edit-task-assignee">{t("task.item.assignee")}</label>
              <select id="edit-task-assignee" class="nk-input" disabled={!canWrite} data-testid="edit-task-assignee" bind:value={editAssigneeUid}>
                <option value="">{t("task.item.unassigned")}</option>
                {#each workspace.assignables as subj (subj.subject_uid)}
                  <option value={subj.subject_uid}>{subjectLabel(subj)}</option>
                {/each}
              </select>
            </div>
            <div class="nk-field">
              <label for="edit-task-start">{t("task.item.start_date")}</label>
              <input id="edit-task-start" class="nk-input" type="date" disabled={!canWrite} data-testid="edit-task-start" bind:value={editStartDate} />
            </div>
            <div class="nk-field">
              <label for="edit-task-due">{t("task.item.due_date")}</label>
              <input id="edit-task-due" class="nk-input" type="date" disabled={!canWrite} data-testid="edit-task-due" bind:value={editDueDate} />
            </div>
          </div>
          <div class="nk-field">
            <label for="edit-task-tags">{t("task.item.tags")}</label>
            <input id="edit-task-tags" class="nk-input" type="text" disabled={!canWrite} data-testid="edit-task-tags" bind:value={editTagsInput} />
          </div>
          <fieldset class="nk-field" style="border: none; padding: 0;">
            <legend>{t("task.item.watchers")}</legend>
            <div class="nk-row">
              {#each workspace.assignables as subj (subj.subject_uid)}
                <label class="nk-row">
                  <input
                    type="checkbox"
                    disabled={!canWrite}
                    checked={editWatcherUids.includes(subj.subject_uid)}
                    onchange={() => toggleEditWatcher(subj.subject_uid)}
                  />
                  <span>{subj.display_name}</span>
                </label>
              {/each}
            </div>
          </fieldset>

          {#if canWrite}
            <div class="nk-row">
              <button type="submit" class="nk-button nk-button-primary" disabled={busy} data-testid="save-task-btn">
                {t("task.item.save")}
              </button>
              <button type="button" class="nk-button nk-button-danger" disabled={busy} data-testid="delete-task-btn" onclick={() => void handleDeleteTask()}>
                {t("task.item.delete")}
              </button>
            </div>
          {/if}
        </form>

        <hr />
        <h3>{t("task.item.subtasks")}</h3>
        {#if selectedSubtasks.length > 0}
          <ul class="nk-list" data-testid="subtasks-list">
            {#each selectedSubtasks as sub (sub.task_uid)}
              <li class="nk-list-item">
                <button type="button" class="nk-link-btn" onclick={() => selectTask(sub)}>
                  {sub.title}
                </button>
                <span class="nk-muted">{t(`task.status.${sub.status}`)}</span>
              </li>
            {/each}
          </ul>
        {/if}
        {#if canWrite}
          <form class="nk-row" onsubmit={handleAddSubtask} data-testid="add-subtask-form">
            <input
              class="nk-input"
              type="text"
              aria-label={t("task.item.subtask_add")}
              placeholder={t("task.item.subtask_add")}
              data-testid="new-subtask-title"
              bind:value={newSubtaskTitle}
            />
            <button type="submit" class="nk-button" disabled={busy} data-testid="add-subtask-btn">
              {t("task.item.subtask_add")}
            </button>
          </form>
        {/if}

        <hr />
        <h3>{t("task.deps.heading")}</h3>
        {#if selectedTask.predecessor_uids.length > 0}
          <ul class="nk-list" data-testid="deps-list">
            {#each selectedTask.predecessor_uids as puid (puid)}
              <li class="nk-list-item">
                <span>{taskTitleByUid(puid)}</span>
                {#if canWrite}
                  <button type="button" class="nk-button" disabled={busy} onclick={() => void handleRemoveDependency(puid)}>
                    {t("task.deps.remove")}
                  </button>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
        {#if canWrite}
          <form class="nk-row" onsubmit={handleAddDependency} data-testid="add-dep-form">
            <select class="nk-input" aria-label={t("task.deps.heading")} data-testid="dep-select" bind:value={selectedPredUid}>
              <option value="">{t("task.deps.heading")}</option>
              {#each workspace.tasks.filter((x) => x.task_uid !== selectedTask.task_uid) as cand (cand.task_uid)}
                <option value={cand.task_uid}>{cand.title}</option>
              {/each}
            </select>
            <button type="submit" class="nk-button" disabled={busy} data-testid="add-dep-btn">
              {t("task.deps.add")}
            </button>
          </form>
        {/if}

        <hr />
        <section data-testid="task-linked-records">
          <h3>{ftTables("tables.detail.linked_records_heading")}</h3>
          {#if loadingLinkedRecords}
            <p class="nk-muted">{ftTables("tables.detail.linked_records_loading")}</p>
          {:else if linkedRecords.length === 0}
            <p class="nk-muted">{ftTables("tables.detail.linked_records_empty")}</p>
          {:else}
            <ul class="nk-list">
              {#each linkedRecords as link (link.link_uid)}
                <li class="nk-list-item">
                  <button
                    type="button"
                    class="nk-button-link"
                    data-testid={`task-linked-record-${link.record_uid}`}
                    onclick={() => handleOpenLinkedRecord(link)}
                  >
                    <strong>{link.primary_value || link.record_title || link.record_uid}</strong>
                  </button>
                  <span class="nk-muted">{link.table_name}</span>
                </li>
              {/each}
            </ul>
          {/if}
        </section>

        <hr />
        <CommentThread
          {t}
          {projectUid}
          resourceType="task"
          resourceUid={selectedTask.task_uid}
          {canWrite}
        />
      </aside>
    {/if}
  </div>
{/if}

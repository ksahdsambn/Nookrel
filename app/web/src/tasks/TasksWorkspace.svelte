<script lang="ts">
  import { onMount, type Component } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";
  import { formatFeatureMessage, loadFeatureCatalog } from "../i18n/feature";
  import type { Locale, MessageCatalog, MessageParams } from "../i18n/index";
  import type { TaskLinkedRecordDto } from "../tables/types";
  import ActionMenu, { type ActionMenuItem } from "../ui/ActionMenu.svelte";
  import Icon from "../ui/Icon.svelte";
  import { liquidGlass, spotlight } from "../ui/liquidGlass";
  import Popover from "../ui/Popover.svelte";
  import SlideDrawer from "../ui/SlideDrawer.svelte";
  import ViewStateBanner from "../ui/ViewStateBanner.svelte";
  import TaskDetailDrawer, { type TaskUpdatePayload } from "./TaskDetailDrawer.svelte";
  import TaskManageDrawer from "./TaskManageDrawer.svelte";
  import TaskQuickAdd from "./TaskQuickAdd.svelte";
  import TaskRow from "./TaskRow.svelte";
  import {
    formatShortDueDate,
    getAvatarInitials,
    isTaskOverdue,
    todayIsoLocal,
    type QuickCreateTaskPayload,
    type RecurrenceSeriesItem,
    type TaskItem,
    type TaskStatus,
    type TaskWorkspaceResponse,
    type Translator,
  } from "./types";

  let {
    t,
    locale = "zh-CN",
    projectUid,
    initialTaskUid = null,
    onNavigate,
    onOpenRecord,
  }: {
    t: Translator;
    locale?: Locale;
    projectUid: string;
    initialTaskUid?: string | null;
    onNavigate?: (path: string) => void;
    onOpenRecord?: (deepLink: string, fromTaskUid: string) => void;
  } = $props();

  let tasksCatalog = $state.raw<MessageCatalog>({});
  $effect(() => {
    const loc = locale;
    void loadFeatureCatalog("tasks", loc)
      .then((cat) => {
        tasksCatalog = cat;
      })
      .catch(() => {});
  });

  const tf: Translator = (id: string, params?: MessageParams) =>
    formatFeatureMessage(locale, tasksCatalog, t, id, params);

  let workspace = $state<TaskWorkspaceResponse | null>(null);
  let recurSeries = $state<RecurrenceSeriesItem[]>([]);
  let loading = $state(true);
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  // Views & Popovers / Drawers
  let viewMode = $state<"list" | "board" | "calendar">("list");
  let filterPopoverOpen = $state(false);
  let createListPopoverOpen = $state(false);
  let manageDrawerOpen = $state(false);
  let manageDrawerTab = $state<"milestones" | "recurrences">("milestones");
  let dispatchOpen = $state(false);
  let AgentDispatchComp = $state<Component<any> | null>(null);

  // Filters
  let selectedListUid = $state<string>("all");
  let filterStatus = $state<string>("all");
  let filterAssignee = $state<string>("all");
  let filterPriority = $state<string>("all");
  let showCompletedByDefault = $state(false);

  // List collapse & completed disclosure & quick-add open state
  let collapsedLists = $state<Record<string, boolean>>({});
  let expandedDoneLists = $state<Record<string, boolean>>({});
  let openQuickAddKey = $state<string | null>(null);

  // New list input
  let newListName = $state("");

  // Selected task detail + linked records
  let selectedTaskUid = $state<string | null>(null);
  let appliedInitialTaskUid = $state<string | null>(null);
  let linkedRecords = $state<TaskLinkedRecordDto[]>([]);
  let loadingLinkedRecords = $state(false);
  let linkedRecordsSeq = 0;
  let restoreWarnings = $state<string[]>([]);

  // Batch mode & undo
  let batchMode = $state(false);
  let selectedTaskUids = $state<string[]>([]);
  let batchAssigneeUid = $state("");
  let batchDueDate = $state("");
  let batchTagName = $state("");
  let batchMoveListUid = $state("");
  let lastBatchUid = $state<string | null>(null);
  let lastBatchCount = $state(0);
  let lastUndoInfo = $state<{ restored: number; conflicted: number } | null>(null);

  // Drag & Calendar state
  let draggedTaskUid = $state<string | null>(null);
  const nowDate = new Date();
  let calYear = $state(nowDate.getFullYear());
  let calMonth = $state(nowDate.getMonth() + 1);

  const boardStatuses: readonly TaskStatus[] = ["todo", "in_progress", "blocked", "done"];
  const todayIso = $derived(todayIsoLocal());

  const canWrite = $derived(
    workspace !== null &&
      workspace.project_status === "active" &&
      (workspace.my_role === "project_admin" || workspace.my_role === "editor"),
  );

  const activeFilterCount = $derived.by(() => {
    let n = 0;
    if (selectedListUid !== "all") n++;
    if (filterStatus !== "all") n++;
    if (filterAssignee !== "all") n++;
    if (filterPriority !== "all") n++;
    return n;
  });

  const filteredTopTasks = $derived.by(() => {
    if (!workspace) return [];
    return workspace.tasks.filter((item) => {
      if (item.parent_task_uid !== null) return false;
      if (selectedListUid === "ungrouped" && item.list_uid !== null) return false;
      if (selectedListUid !== "all" && selectedListUid !== "ungrouped" && item.list_uid !== selectedListUid) {
        return false;
      }
      if (filterStatus === "active" && item.status === "done") return false;
      if (filterStatus !== "all" && filterStatus !== "active" && item.status !== filterStatus) {
        return false;
      }
      if (filterAssignee === "unassigned" && item.assignee_uid !== null) return false;
      if (filterAssignee !== "all" && filterAssignee !== "unassigned" && item.assignee_uid !== filterAssignee) {
        return false;
      }
      if (filterPriority !== "all" && item.priority !== filterPriority) return false;
      return true;
    });
  });

  interface ListGroupView {
    key: string;
    listUid: string | null;
    name: string;
    activeTasks: TaskItem[];
    doneTasks: TaskItem[];
    totalCount: number;
  }

  const listGroups = $derived.by((): ListGroupView[] => {
    if (!workspace) return [];
    const groups: ListGroupView[] = [];

    const buildGroup = (key: string, listUid: string | null, name: string): ListGroupView => {
      const items = filteredTopTasks.filter((x) => x.list_uid === listUid);
      const activeTasks = items.filter((x) => x.status !== "done");
      const doneTasks = items.filter((x) => x.status === "done");
      return {
        key,
        listUid,
        name,
        activeTasks,
        doneTasks,
        totalCount: items.length,
      };
    };

    if (selectedListUid === "all") {
      for (const lst of workspace.lists) {
        groups.push(buildGroup(lst.list_uid, lst.list_uid, lst.name));
      }
      const ungrouped = buildGroup(
        "ungrouped",
        null,
        workspace.lists.length === 0
          ? tf("tasks.ui.default_list_name")
          : tf("task.list.ungrouped"),
      );
      if (ungrouped.totalCount > 0 || workspace.lists.length === 0) {
        groups.push(ungrouped);
      }
    } else if (selectedListUid === "ungrouped") {
      groups.push(buildGroup("ungrouped", null, t("task.list.ungrouped")));
    } else {
      const target = workspace.lists.find((l) => l.list_uid === selectedListUid);
      if (target) {
        groups.push(buildGroup(target.list_uid, target.list_uid, target.name));
      }
    }

    return groups;
  });

  const selectedTask = $derived.by(() => {
    if (!workspace || !selectedTaskUid) return null;
    return workspace.tasks.find((x) => x.task_uid === selectedTaskUid) ?? null;
  });

  const selectedSubtasks = $derived.by(() => {
    if (!workspace || !selectedTaskUid) return [];
    return workspace.tasks.filter((x) => x.parent_task_uid === selectedTaskUid);
  });

  const weekdayLabels = $derived([
    tf("tasks.ui.weekday.mon"),
    tf("tasks.ui.weekday.tue"),
    tf("tasks.ui.weekday.wed"),
    tf("tasks.ui.weekday.thu"),
    tf("tasks.ui.weekday.fri"),
    tf("tasks.ui.weekday.sat"),
    tf("tasks.ui.weekday.sun"),
  ]);

  interface CalendarCell {
    key: string;
    iso: string | null;
    dayNum: number | null;
  }

  const calendarCells = $derived.by((): CalendarCell[] => {
    const firstDayUtc = new Date(Date.UTC(calYear, calMonth - 1, 1));
    // Convert Sunday=0..Saturday=6 into Monday=0..Sunday=6
    const leadingBlanks = (firstDayUtc.getUTCDay() + 6) % 7;
    const daysInMonth = new Date(Date.UTC(calYear, calMonth, 0)).getUTCDate();
    const mm = String(calMonth).padStart(2, "0");
    const cells: CalendarCell[] = [];
    for (let i = 0; i < leadingBlanks; i++) {
      cells.push({ key: `blank-${i}`, iso: null, dayNum: null });
    }
    for (let d = 1; d <= daysInMonth; d++) {
      const iso = `${calYear}-${mm}-${String(d).padStart(2, "0")}`;
      cells.push({ key: iso, iso, dayNum: d });
    }
    return cells;
  });

  const moreMenuItems = $derived.by((): ActionMenuItem[] => {
    const items: ActionMenuItem[] = [];
    if (canWrite) {
      items.push({
        id: "batch",
        label: tf("tasks.ui.batch_actions"),
        icon: "check-square",
        active: batchMode,
        testid: "toggle-batch-mode-btn",
        onSelect: () => {
          batchMode = !batchMode;
          if (!batchMode) selectedTaskUids = [];
        },
      });
    }
    const msCount = workspace?.milestones.length ?? 0;
    const activeRecurCount = recurSeries.filter((s) => s.status === "active").length;
    items.push(
      {
        id: "milestones",
        label: t("task.milestone.heading"),
        icon: "flag",
        ...(msCount > 0 ? { hint: String(msCount) } : {}),
        testid: "open-milestones-btn",
        onSelect: () => {
          manageDrawerTab = "milestones";
          manageDrawerOpen = true;
        },
      },
      {
        id: "recurrences",
        label: t("task.recur.heading"),
        icon: "repeat",
        ...(activeRecurCount > 0 ? { hint: String(activeRecurCount) } : {}),
        testid: "open-recurrences-btn",
        onSelect: () => {
          manageDrawerTab = "recurrences";
          manageDrawerOpen = true;
        },
      },
      {
        id: "agent-dispatch",
        label: t("tasks.dispatch.open_btn"),
        icon: "cpu",
        dividerBefore: true,
        testid: "open-agent-dispatch-btn",
        onSelect: () => void openAgentDispatch(),
      },
    );
    return items;
  });

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      return t((err as ApiError).message_id);
    }
    return t("system.error.internal");
  }

  function resetFilters(): void {
    selectedListUid = "all";
    filterStatus = "all";
    filterAssignee = "all";
    filterPriority = "all";
  }

  async function openAgentDispatch(): Promise<void> {
    dispatchOpen = true;
    if (!AgentDispatchComp) {
      const mod = await import("./AgentDispatchPanel.svelte");
      AgentDispatchComp = mod.default;
    }
  }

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

  function selectTask(task: TaskItem, syncUrl = true): void {
    selectedTaskUid = task.task_uid;
    appliedInitialTaskUid = task.task_uid;
    errorMsg = null;
    infoMsg = null;
    restoreWarnings = [];
    if (syncUrl) {
      onNavigate?.(
        `/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(task.task_uid)}`,
      );
    }
  }

  function closeDetail(syncUrl = true): void {
    const hadTask = selectedTaskUid !== null;
    selectedTaskUid = null;
    appliedInitialTaskUid = null;
    if (syncUrl && hadTask) {
      onNavigate?.(`/projects/${encodeURIComponent(projectUid)}/tasks`);
    }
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
    const targetUid = initialTaskUid ?? null;
    if (!workspace) return;
    if (targetUid) {
      if (appliedInitialTaskUid === targetUid && selectedTaskUid === targetUid) return;
      const found = workspace.tasks.find((x) => x.task_uid === targetUid);
      if (found) {
        selectTask(found, false);
      }
    } else if (appliedInitialTaskUid !== null) {
      closeDetail(false);
    }
  });

  async function loadWorkspace(silent = false): Promise<void> {
    if (!silent) loading = true;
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
      if (!silent) {
        const firstDue = ws.tasks.find((x) => x.due_date && x.due_date.length >= 7)?.due_date;
        if (firstDue && !selectedTaskUid) {
          const y = Number(firstDue.slice(0, 4));
          const m = Number(firstDue.slice(5, 7));
          if (y >= 2000 && m >= 1 && m <= 12) {
            calYear = y;
            calMonth = m;
          }
        }
      }
      if (selectedTaskUid && !ws.tasks.some((x) => x.task_uid === selectedTaskUid)) {
        selectedTaskUid = null;
      }
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      if (!silent) loading = false;
    }
  }

  async function handleCreateList(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!newListName.trim() || busy) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/task-lists`, {
        method: "POST",
        csrf: true,
        body: { name: newListName.trim() },
      });
      newListName = "";
      createListPopoverOpen = false;
      await loadWorkspace(true);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleQuickCreateTask(payload: QuickCreateTaskPayload): Promise<boolean> {
    if (!payload.title.trim()) return false;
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
            title: payload.title.trim(),
            description: "",
            list_uid: payload.list_uid,
            milestone_uid: null,
            priority: payload.priority,
            assignee_uid: payload.assignee_uid,
            watcher_uids: [],
            tag_names: [],
            start_date: null,
            due_date: payload.due_date,
          },
        },
      );
      if (payload.status && payload.status !== "todo") {
        await apiRequest<TaskItem>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(created.task_uid)}/status`,
          { method: "POST", csrf: true, body: { status: payload.status } },
        );
      }
      await loadWorkspace(true);
      return true;
    } catch (err) {
      errorMsg = formatErr(err);
      return false;
    } finally {
      busy = false;
    }
  }

  async function handleToggleTaskComplete(task: TaskItem): Promise<void> {
    if (!canWrite || busy || task.is_cancelled) return;
    const target = task.status === "done" ? "reopen" : "done";
    await handleStatusTransition(task.task_uid, target);
  }

  async function handleSaveTask(taskUid: string, payload: TaskUpdatePayload): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<TaskItem>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}`,
        {
          method: "POST",
          csrf: true,
          body: payload,
        },
      );
      await loadWorkspace(true);
      infoMsg = t("task.item.saved");
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleStatusTransition(
    taskUid: string,
    target: string,
    extra?: { blocked_reason?: string; blocked_next_step?: string },
  ): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<TaskItem>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}/status`,
        {
          method: "POST",
          csrf: true,
          body: {
            status: target,
            blocked_reason: target === "blocked" ? extra?.blocked_reason : undefined,
            blocked_next_step: target === "blocked" ? extra?.blocked_next_step : undefined,
          },
        },
      );
      await loadWorkspace(true);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleCancelTask(taskUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    try {
      await apiRequest<TaskItem>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}/cancel`,
        { method: "POST", csrf: true, body: {} },
      );
      await loadWorkspace(true);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleRestoreTask(taskUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    try {
      const res = await apiRequest<{ task: TaskItem; warnings: string[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}/restore`,
        { method: "POST", csrf: true, body: {} },
      );
      restoreWarnings = res.warnings;
      await loadWorkspace(true);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleDeleteTask(taskUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}/delete`,
        { method: "POST", csrf: true, body: {} },
      );
      if (selectedTaskUid === taskUid) closeDetail(true);
      await loadWorkspace(true);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleAddSubtask(parentTask: TaskItem, title: string): Promise<boolean> {
    busy = true;
    errorMsg = null;
    try {
      await apiRequest<TaskItem>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks`,
        {
          method: "POST",
          csrf: true,
          body: {
            title,
            parent_task_uid: parentTask.task_uid,
            list_uid: parentTask.list_uid,
          },
        },
      );
      await loadWorkspace(true);
      return true;
    } catch (err) {
      errorMsg = formatErr(err);
      return false;
    } finally {
      busy = false;
    }
  }

  async function handleAddDependency(taskUid: string, predUid: string): Promise<boolean> {
    busy = true;
    errorMsg = null;
    try {
      await apiRequest<TaskItem>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}/dependencies`,
        { method: "POST", csrf: true, body: { depends_on_task_uid: predUid } },
      );
      await loadWorkspace(true);
      return true;
    } catch (err) {
      errorMsg = formatErr(err);
      return false;
    } finally {
      busy = false;
    }
  }

  async function handleRemoveDependency(taskUid: string, predUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    try {
      await apiRequest<TaskItem>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}/dependencies/remove`,
        { method: "POST", csrf: true, body: { depends_on_task_uid: predUid } },
      );
      await loadWorkspace(true);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  // Milestones & Recurrences handlers
  async function handleCreateMilestone(title: string, dueDate: string | null): Promise<boolean> {
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/milestones`, {
        method: "POST",
        csrf: true,
        body: { title, due_date: dueDate },
      });
      await loadWorkspace(true);
      return true;
    } catch (err) {
      errorMsg = formatErr(err);
      return false;
    } finally {
      busy = false;
    }
  }

  async function handleCreateRecurrence(payload: {
    title: string;
    frequency: "daily" | "weekly" | "monthly" | "custom_days";
    interval_value: number;
    schedule_mode: "fixed_date" | "after_completion";
    first_due_date: string;
  }): Promise<boolean> {
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/recurrences`, {
        method: "POST",
        csrf: true,
        body: payload,
      });
      await loadWorkspace(true);
      return true;
    } catch (err) {
      errorMsg = formatErr(err);
      return false;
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
      await loadWorkspace(true);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleEditFollowingRecurrence(seriesUid: string, title: string): Promise<boolean> {
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/recurrences/${encodeURIComponent(seriesUid)}`,
        { method: "POST", csrf: true, body: { title } },
      );
      await loadWorkspace(true);
      return true;
    } catch (err) {
      errorMsg = formatErr(err);
      return false;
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
      await loadWorkspace(true);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  // Batch handlers
  function toggleSelectTask(uid: string): void {
    if (selectedTaskUids.includes(uid)) {
      selectedTaskUids = selectedTaskUids.filter((x) => x !== uid);
    } else {
      selectedTaskUids = [...selectedTaskUids, uid];
    }
  }

  function toggleSelectAllVisible(): void {
    const visible = filteredTopTasks.map((x) => x.task_uid);
    const allSelected = visible.length > 0 && visible.every((u) => selectedTaskUids.includes(u));
    if (allSelected) {
      selectedTaskUids = selectedTaskUids.filter((u) => !visible.includes(u));
    } else {
      selectedTaskUids = Array.from(new Set([...selectedTaskUids, ...visible]));
    }
  }

  async function runBatchOp(
    op: "assign" | "reschedule" | "add_tag" | "move_list" | "complete",
  ): Promise<void> {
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
      await loadWorkspace(true);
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
      await loadWorkspace(true);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  // Board & Calendar drag-drop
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

  function jumpToTodayMonth(): void {
    const d = new Date();
    calYear = d.getFullYear();
    calMonth = d.getMonth() + 1;
  }

  function handleTaskDragStart(ev: DragEvent, taskUid: string): void {
    if (!canWrite) return;
    draggedTaskUid = taskUid;
    ev.dataTransfer?.setData("text/plain", taskUid);
  }

  function handleAllowDrop(ev: DragEvent): void {
    if (!canWrite) return;
    ev.preventDefault();
  }

  async function handleBoardDrop(ev: DragEvent, targetStatus: TaskStatus): Promise<void> {
    ev.preventDefault();
    if (!canWrite || !workspace) return;
    const tuid = ev.dataTransfer?.getData("text/plain") || draggedTaskUid;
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
        { method: "POST", csrf: true, body: { status: targetStatus } },
      );
      await loadWorkspace(true);
    } catch (err) {
      if (workspace) {
        workspace = {
          ...workspace,
          tasks: workspace.tasks.map((x) => (x.task_uid === tuid ? { ...x, status: prevStatus } : x)),
        };
      }
      errorMsg = `${t("task.drag.reverted")}: ${formatErr(err)}`;
    }
  }

  async function handleCalendarDrop(ev: DragEvent, targetDateIso: string | null): Promise<void> {
    ev.preventDefault();
    if (!canWrite || !workspace) return;
    const tuid = ev.dataTransfer?.getData("text/plain") || draggedTaskUid;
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
        { method: "POST", csrf: true, body: { due_date: targetDateIso } },
      );
      await loadWorkspace(true);
    } catch (err) {
      if (workspace) {
        workspace = {
          ...workspace,
          tasks: workspace.tasks.map((x) => (x.task_uid === tuid ? { ...x, due_date: prevDue } : x)),
        };
      }
      errorMsg = `${t("task.drag.reverted")}: ${formatErr(err)}`;
    }
  }

  function statusDotClass(st: TaskStatus): string {
    if (st === "done") return "is-done";
    if (st === "blocked") return "is-blocked";
    if (st === "in_progress") return "is-progress";
    return "is-todo";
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
  <div class={`tw-page ${viewMode === "list" ? "is-centered" : "is-wide"}`} data-testid="tasks-workspace">
    {#if errorMsg}
      <div class="nk-alert-error tw-banner" role="alert" data-testid="tasks-error">
        <span>{errorMsg}</span>
        <button
          type="button"
          class="nk-icon-btn nk-icon-btn--sm"
          aria-label={tf("tasks.ui.dismiss")}
          onclick={() => (errorMsg = null)}
        >
          <Icon name="close" size={14} />
        </button>
      </div>
    {/if}
    {#if infoMsg}
      <div class="nk-alert-success tw-banner" role="status" data-testid="tasks-info">
        <span>{infoMsg}</span>
        <button
          type="button"
          class="nk-icon-btn nk-icon-btn--sm"
          aria-label={tf("tasks.ui.dismiss")}
          onclick={() => (infoMsg = null)}
        >
          <Icon name="close" size={14} />
        </button>
      </div>
    {/if}

    {#if lastBatchUid}
      <div class="nk-alert-success tw-banner" role="status" data-testid="batch-undo-banner">
        <span>{tf("task.batch.done_summary", { count: lastBatchCount })}</span>
        <button
          type="button"
          class="nk-button tw-sm-btn"
          disabled={busy}
          data-testid="batch-undo-btn"
          onclick={() => void handleUndoBatch()}
        >
          <Icon name="undo" size={13} />
          {tf("task.batch.undo")}
        </button>
      </div>
    {/if}
    {#if lastUndoInfo}
      <div class="nk-alert-success tw-banner" role="status" data-testid="batch-undo-result">
        <span>
          {tf("task.batch.undo_summary", {
            restored: lastUndoInfo.restored,
            conflicted: lastUndoInfo.conflicted,
          })}
        </span>
        <button
          type="button"
          class="nk-icon-btn nk-icon-btn--sm"
          aria-label={tf("tasks.ui.dismiss")}
          onclick={() => (lastUndoInfo = null)}
        >
          <Icon name="close" size={14} />
        </button>
      </div>
    {/if}

    <!-- Single Slim Floating Liquid Glass Command Bar -->
    <div
      class="nk-sheet liquid-glass nk-spotlight tw-topbar-panel"
      use:liquidGlass
      use:spotlight
    >
      <div class="nk-toolbar tw-topbar">
        <div class="nk-toolbar-left">
          <div
            class="nk-pill-tabs"
            role="tablist"
            aria-label={tf("tasks.ui.task_views")}
            data-testid="task-view-switcher"
          >
            <button
              type="button"
              role="tab"
              class={`nk-pill-tab ${viewMode === "list" ? "is-active" : ""}`}
              aria-selected={viewMode === "list"}
              data-testid="view-tab-list"
              onclick={() => (viewMode = "list")}
            >
              <Icon name="list" size={15} />
              <span>{tf("tasks.ui.view_list")}</span>
            </button>
            <button
              type="button"
              role="tab"
              class={`nk-pill-tab ${viewMode === "board" ? "is-active" : ""}`}
              aria-selected={viewMode === "board"}
              data-testid="view-tab-board"
              onclick={() => (viewMode = "board")}
            >
              <Icon name="kanban" size={15} />
              <span>{tf("tasks.ui.view_board")}</span>
            </button>
            <button
              type="button"
              role="tab"
              class={`nk-pill-tab ${viewMode === "calendar" ? "is-active" : ""}`}
              aria-selected={viewMode === "calendar"}
              data-testid="view-tab-calendar"
              onclick={() => (viewMode = "calendar")}
            >
              <Icon name="calendar" size={15} />
              <span>{tf("tasks.ui.view_calendar")}</span>
            </button>
          </div>
        </div>

        <div class="nk-toolbar-right">
          <!-- Filter Popover -->
          <Popover
            bind:open={filterPopoverOpen}
            align="right"
            width="20rem"
            label={tf("tasks.ui.filter_tasks")}
            testid="tasks-filter-popover"
          >
            {#snippet trigger({ toggle, open })}
              <button
                type="button"
                class={`nk-btn-ghost ${open || activeFilterCount > 0 ? "is-active" : ""}`}
                aria-expanded={open}
                data-testid="tasks-filter-btn"
                onclick={toggle}
              >
                <Icon name="filter" size={15} />
                <span>{tf("tasks.ui.filter")}</span>
                {#if activeFilterCount > 0}
                  <span class="nk-badge nk-badge--accent">{activeFilterCount}</span>
                {/if}
              </button>
            {/snippet}

            {#snippet children({ close })}
              <div class="tw-pop-stack">
                <div class="tw-pop-head">
                  <strong>{tf("tasks.ui.filter_tasks")}</strong>
                  {#if activeFilterCount > 0}
                    <button type="button" class="nk-button-link tw-reset-link" onclick={resetFilters}>
                      {tf("tasks.ui.reset")}
                    </button>
                  {/if}
                </div>

                <label class="tw-pop-field">
                  <span>{tf("task.list.heading")}</span>
                  <select class="nk-input" data-testid="filter-list-select" bind:value={selectedListUid}>
                    <option value="all">{tf("task.list.all")}</option>
                    <option value="ungrouped">{tf("task.list.ungrouped")}</option>
                    {#each workspace?.lists ?? [] as lst (lst.list_uid)}
                      <option value={lst.list_uid}>{lst.name}</option>
                    {/each}
                  </select>
                </label>

                <label class="tw-pop-field">
                  <span>{tf("tasks.ui.status")}</span>
                  <select class="nk-input" data-testid="filter-status-select" bind:value={filterStatus}>
                    <option value="all">{tf("tasks.ui.all_statuses")}</option>
                    <option value="active">{tf("tasks.ui.open_only")}</option>
                    <option value="todo">{tf("task.status.todo")}</option>
                    <option value="in_progress">{tf("task.status.in_progress")}</option>
                    <option value="blocked">{tf("task.status.blocked")}</option>
                    <option value="done">{tf("task.status.done")}</option>
                  </select>
                </label>

                <label class="tw-pop-field">
                  <span>{tf("task.item.assignee")}</span>
                  <select class="nk-input" data-testid="filter-assignee-select" bind:value={filterAssignee}>
                    <option value="all">{tf("tasks.ui.all_assignees")}</option>
                    <option value="unassigned">{tf("task.item.unassigned")}</option>
                    {#each workspace?.assignables ?? [] as subj (subj.subject_uid)}
                      <option value={subj.subject_uid}>{subj.display_name}</option>
                    {/each}
                  </select>
                </label>

                <label class="tw-pop-field">
                  <span>{tf("task.item.priority")}</span>
                  <select class="nk-input" data-testid="filter-priority-select" bind:value={filterPriority}>
                    <option value="all">{tf("tasks.ui.all_priorities")}</option>
                    <option value="urgent">{tf("task.priority.urgent")}</option>
                    <option value="high">{tf("task.priority.high")}</option>
                    <option value="medium">{tf("task.priority.medium")}</option>
                    <option value="low">{tf("task.priority.low")}</option>
                  </select>
                </label>

                {#if viewMode === "list"}
                  <label class="tw-pop-check">
                    <input type="checkbox" bind:checked={showCompletedByDefault} />
                    <span>{tf("tasks.ui.expand_completed")}</span>
                  </label>
                {/if}

                <div class="nk-row" style="justify-content: flex-end; margin-top: 0.25rem;">
                  <button type="button" class="nk-button tw-sm-btn" onclick={close}>
                    {tf("tasks.ui.done")}
                  </button>
                </div>
              </div>
            {/snippet}
          </Popover>

          <!-- + New List Popover -->
          {#if canWrite}
            <Popover
              bind:open={createListPopoverOpen}
              align="right"
              width="18.5rem"
              label={tf("task.list.create")}
              testid="create-list-popover"
            >
              {#snippet trigger({ toggle, open })}
                <button
                  type="button"
                  class="nk-button nk-button-primary liquid-glass-primary tw-new-list-btn"
                  aria-expanded={open}
                  data-testid="open-create-list-btn"
                  onclick={toggle}
                >
                  <Icon name="plus" size={15} />
                  <span>{tf("task.list.create")}</span>
                </button>
              {/snippet}

              {#snippet children({ close })}
                <form class="tw-pop-stack" onsubmit={(e) => void handleCreateList(e)} data-testid="create-list-form">
                  <strong>{tf("task.list.create")}</strong>
                  <input
                    class="nk-input"
                    type="text"
                    required
                    aria-label={tf("task.list.new_placeholder")}
                    placeholder={tf("task.list.new_placeholder")}
                    data-testid="new-list-name"
                    bind:value={newListName}
                  />
                  <div class="nk-row" style="justify-content: flex-end;">
                    <button type="button" class="nk-btn-ghost tw-sm-btn" onclick={close}>
                      {tf("tasks.ui.cancel")}
                    </button>
                    <button
                      type="submit"
                      class="nk-button nk-button-primary tw-sm-btn"
                      disabled={busy || !newListName.trim()}
                      data-testid="create-list-btn"
                    >
                      {tf("tasks.ui.create")}
                    </button>
                  </div>
                </form>
              {/snippet}
            </Popover>
          {/if}

          <!-- ... More Tools Menu -->
          <ActionMenu
            items={moreMenuItems}
            label={tf("tasks.ui.more_task_tools")}
            testid="tasks-more-menu-btn"
            menuTestid="tasks-more-menu"
          />
        </div>
      </div>

      <!-- Quiet Active Filter Strip (only shown when filters are active) -->
      {#if activeFilterCount > 0}
        <div class="tw-filter-strip">
          <span class="nk-muted">{tf("tasks.ui.filtered_prefix")}</span>
          {#if selectedListUid !== "all"}
            <span class="nk-badge nk-badge--accent">
              {selectedListUid === "ungrouped"
                ? tf("task.list.ungrouped")
                : workspace.lists.find((l) => l.list_uid === selectedListUid)?.name ?? selectedListUid}
            </span>
          {/if}
          {#if filterStatus !== "all"}
            <span class="nk-badge nk-badge--accent">
              {filterStatus === "active"
                ? tf("tasks.ui.open_only")
                : tf(`task.status.${filterStatus}`)}
            </span>
          {/if}
          {#if filterAssignee !== "all"}
            <span class="nk-badge nk-badge--accent">
              {filterAssignee === "unassigned"
                ? tf("task.item.unassigned")
                : workspace.assignables.find((a) => a.subject_uid === filterAssignee)?.display_name ??
                  filterAssignee}
            </span>
          {/if}
          {#if filterPriority !== "all"}
            <span class="nk-badge nk-badge--accent">{tf(`task.priority.${filterPriority}`)}</span>
          {/if}
          <button type="button" class="nk-button-link tw-reset-link" onclick={resetFilters}>
            {tf("tasks.ui.clear_short")}
          </button>
        </div>
      {/if}
    </div>

    <!-- VIEW 1: Sweeping Liquid Glass Panels per Task List Group -->
    {#if viewMode === "list"}
      <div class="tw-list-canvas" data-testid="tasks-list">
        {#if listGroups.length === 0}
          <div class="nk-sheet liquid-glass nk-spotlight tw-empty-panel" use:liquidGlass use:spotlight>
            <div class="nk-empty-state">
              <Icon name="list-todo" size={28} />
              <p class="nk-empty-state-title">{tf("tasks.ui.no_matching_tasks")}</p>
              {#if activeFilterCount > 0}
                <button type="button" class="nk-button" onclick={resetFilters}>
                  {tf("tasks.ui.clear_filters")}
                </button>
              {/if}
            </div>
          </div>
        {:else}
          {#each listGroups as grp (grp.key)}
            {@const isCollapsed = !!collapsedLists[grp.key]}
            {@const showDone = showCompletedByDefault || !!expandedDoneLists[grp.key] || filterStatus === "done"}
            <section
              class="nk-sheet liquid-glass nk-spotlight tw-group-panel"
              data-testid={`task-group-${grp.key}`}
              use:liquidGlass
              use:spotlight
            >
              <header class="tw-group-head">
                <button
                  type="button"
                  class="tw-group-toggle"
                  aria-expanded={!isCollapsed}
                  onclick={() =>
                    (collapsedLists = { ...collapsedLists, [grp.key]: !collapsedLists[grp.key] })}
                >
                  <Icon name={isCollapsed ? "chevron-right" : "chevron-down"} size={15} />
                  <h2 class="tw-group-title">{grp.name}</h2>
                  <span class="nk-badge nk-badge--muted">{grp.activeTasks.length}</span>
                </button>
                {#if canWrite}
                  <button
                    type="button"
                    class="nk-icon-btn nk-icon-btn--sm tw-group-add-btn"
                    aria-label={tf("tasks.ui.add_task_to_group", { name: grp.name })}
                    title={tf("tasks.ui.add_task")}
                    onclick={() => {
                      collapsedLists = { ...collapsedLists, [grp.key]: false };
                      openQuickAddKey = grp.key;
                    }}
                  >
                    <Icon name="plus" size={15} />
                  </button>
                {/if}
              </header>

              {#if !isCollapsed}
                <div class="tw-group-body">
                  {#if grp.activeTasks.length > 0}
                    <ul class="tw-rows-ul">
                      {#each grp.activeTasks as item (item.task_uid)}
                        <TaskRow
                          task={item}
                          t={tf}
                          {locale}
                          {canWrite}
                          {batchMode}
                          batchSelected={selectedTaskUids.includes(item.task_uid)}
                          active={selectedTaskUid === item.task_uid}
                          {busy}
                          onOpen={(tk) => selectTask(tk)}
                          onToggleComplete={(tk) => void handleToggleTaskComplete(tk)}
                          onToggleBatchSelect={toggleSelectTask}
                        />
                      {/each}
                    </ul>
                  {/if}

                  {#if canWrite}
                    <TaskQuickAdd
                      t={tf}
                      {locale}
                      listUid={grp.listUid}
                      assignables={workspace.assignables}
                      {busy}
                      autoOpen={openQuickAddKey === grp.key}
                      testidPrefix={`quick-add-${grp.key}`}
                      onCreate={handleQuickCreateTask}
                      onCancel={() => {
                        if (openQuickAddKey === grp.key) openQuickAddKey = null;
                      }}
                    />
                  {/if}

                  {#if grp.doneTasks.length > 0}
                    <div class="tw-done-block">
                      <button
                        type="button"
                        class="tw-done-toggle"
                        aria-expanded={showDone}
                        onclick={() =>
                          (expandedDoneLists = {
                            ...expandedDoneLists,
                            [grp.key]: !expandedDoneLists[grp.key],
                          })}
                      >
                        <Icon name={showDone ? "chevron-down" : "chevron-right"} size={13} />
                        <span>
                          {tf("task.status.done")} ({grp.doneTasks.length})
                        </span>
                      </button>
                      {#if showDone}
                        <ul class="tw-rows-ul tw-done-ul">
                          {#each grp.doneTasks as item (item.task_uid)}
                            <TaskRow
                              task={item}
                              t={tf}
                              {locale}
                              {canWrite}
                              {batchMode}
                              batchSelected={selectedTaskUids.includes(item.task_uid)}
                              active={selectedTaskUid === item.task_uid}
                              {busy}
                              onOpen={(tk) => selectTask(tk)}
                              onToggleComplete={(tk) => void handleToggleTaskComplete(tk)}
                              onToggleBatchSelect={toggleSelectTask}
                            />
                          {/each}
                        </ul>
                      {/if}
                    </div>
                  {/if}
                </div>
              {/if}
            </section>
          {/each}
        {/if}
      </div>

    <!-- VIEW 2: 4-Column Sweeping Liquid Glass Kanban Panels -->
    {:else if viewMode === "board"}
      <div class="tw-board-scroll" data-testid="tasks-board-view">
        <div class="tw-board-grid">
          {#each boardStatuses as colStatus (colStatus)}
            {@const colTasks = filteredTopTasks.filter((x) => x.status === colStatus)}
            <div
              class="nk-sheet liquid-glass nk-spotlight tw-board-col"
              role="region"
              aria-label={t(`task.status.${colStatus}`)}
              data-testid={`board-col-${colStatus}`}
              use:liquidGlass
              use:spotlight
              ondragover={handleAllowDrop}
              ondrop={(e) => void handleBoardDrop(e, colStatus)}
            >
              <div class="tw-board-col-head">
                <span class={`tw-status-dot ${statusDotClass(colStatus)}`} aria-hidden="true"></span>
                <h2 class="tw-board-col-title">{t(`task.status.${colStatus}`)}</h2>
                <span class="nk-badge nk-badge--muted">{colTasks.length}</span>
              </div>

              <ul class="tw-board-cards">
                {#each colTasks as item (item.task_uid)}
                  {@const overdue = isTaskOverdue(item.due_date, item.status, item.is_cancelled)}
                  {@const dueLabel = formatShortDueDate(item.due_date, locale, tf)}
                  {@const hasFooter =
                    Boolean(dueLabel) ||
                    Boolean(item.assignee_display_name) ||
                    item.subtask_count > 0 ||
                    item.is_cancelled}
                  <li
                    class={`tw-board-card ${item.priority === "urgent" ? "is-urgent" : item.priority === "high" ? "is-high" : ""} ${item.status === "done" ? "is-done" : ""}`}
                    draggable={canWrite}
                    data-testid={`board-card-${item.task_uid}`}
                    ondragstart={(e) => handleTaskDragStart(e, item.task_uid)}
                  >
                    <div class="tw-card-top">
                      <button
                        type="button"
                        class={`tw-card-check ${item.status === "done" ? "is-checked" : ""}`}
                        disabled={!canWrite || busy || item.is_cancelled}
                        aria-label={item.status === "done"
                          ? t("task.action.reopen")
                          : t("task.action.complete")}
                        onclick={(e) => {
                          e.stopPropagation();
                          void handleToggleTaskComplete(item);
                        }}
                      >
                        {#if item.status === "done"}
                          <Icon name="check" size={11} strokeWidth={2.6} />
                        {/if}
                      </button>
                      <button
                        type="button"
                        class="tw-card-title"
                        onclick={() => selectTask(item)}
                      >
                        {item.title}
                      </button>
                    </div>

                    {#if hasFooter}
                      <div class="tw-card-footer">
                        <div class="tw-card-meta-left">
                          {#if dueLabel}
                            <span class={`tw-card-due ${overdue ? "is-overdue" : ""}`}>
                              {dueLabel}
                            </span>
                          {/if}
                          {#if item.subtask_count > 0}
                            <span class="tw-card-sub">
                              <Icon name="list-todo" size={11} />
                              {item.completed_subtask_count}/{item.subtask_count}
                            </span>
                          {/if}
                          {#if item.is_cancelled}
                            <span class="nk-badge nk-badge--muted">{t("task.status.cancelled")}</span>
                          {/if}
                        </div>

                        {#if item.assignee_display_name}
                          <span class="tw-card-avatar" title={item.assignee_display_name}>
                            {#if item.assignee_kind === "agent"}
                              <Icon name="cpu" size={11} />
                            {:else}
                              {getAvatarInitials(item.assignee_display_name)}
                            {/if}
                          </span>
                        {/if}
                      </div>
                    {/if}
                  </li>
                {/each}
              </ul>

              {#if canWrite && (colStatus === "todo" || colStatus === "in_progress")}
                <div class="tw-board-add">
                  <TaskQuickAdd
                    t={tf}
                    {locale}
                    listUid={selectedListUid !== "all" && selectedListUid !== "ungrouped"
                      ? selectedListUid
                      : null}
                    defaultStatus={colStatus}
                    assignables={workspace.assignables}
                    {busy}
                    compact
                    testidPrefix={`board-add-${colStatus}`}
                    onCreate={handleQuickCreateTask}
                  />
                </div>
              {/if}
            </div>
          {/each}
        </div>
      </div>

    <!-- VIEW 3: Sweeping Liquid Glass 7-Column Mon-Sun Calendar -->
    {:else}
      <div
        class="nk-sheet liquid-glass nk-spotlight tw-cal-wrap"
        data-testid="tasks-calendar-view"
        use:liquidGlass
        use:spotlight
      >
        <div class="tw-cal-header">
          <div class="nk-row" style="gap: 0.35rem;">
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              aria-label={t("task.calendar.prev_month")}
              title={t("task.calendar.prev_month")}
              data-testid="cal-prev-month"
              onclick={() => shiftCalendarMonth(-1)}
            >
              <Icon name="chevron-left" size={16} />
            </button>
            <strong class="tw-cal-month-label" data-testid="cal-month-label">
              {calYear}-{String(calMonth).padStart(2, "0")}
            </strong>
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              aria-label={t("task.calendar.next_month")}
              title={t("task.calendar.next_month")}
              data-testid="cal-next-month"
              onclick={() => shiftCalendarMonth(1)}
            >
              <Icon name="chevron-right" size={16} />
            </button>
          </div>
          <button type="button" class="nk-btn-ghost tw-sm-btn" onclick={jumpToTodayMonth}>
            {tf("tasks.ui.today")}
          </button>
        </div>

        <div class="tw-cal-weekdays">
          {#each weekdayLabels as wd (wd)}
            <div class="tw-cal-wd">{wd}</div>
          {/each}
        </div>

        <div class="tw-cal-grid">
          {#each calendarCells as cell (cell.key)}
            {#if cell.iso === null}
              <div class="tw-cal-cell is-blank" aria-hidden="true"></div>
            {:else}
              {@const dayTasks = filteredTopTasks.filter((x) => x.due_date?.slice(0, 10) === cell.iso)}
              {@const isToday = cell.iso === todayIso}
              <div
                class={`tw-cal-cell ${isToday ? "is-today" : ""}`}
                role="region"
                aria-label={cell.iso}
                data-testid={`cal-cell-${cell.iso}`}
                ondragover={handleAllowDrop}
                ondrop={(e) => void handleCalendarDrop(e, cell.iso)}
              >
                <div class={`tw-cal-day-num ${isToday ? "is-today" : ""}`}>{cell.dayNum}</div>
                <div class="tw-cal-pills">
                  {#each dayTasks as item (item.task_uid)}
                    <div
                      role="button"
                      tabindex="0"
                      class={`tw-cal-task-pill ${item.status === "done" ? "is-done" : ""} ${item.priority === "urgent" ? "is-urgent" : ""}`}
                      draggable={canWrite}
                      data-testid={`cal-task-${item.task_uid}`}
                      ondragstart={(e) => handleTaskDragStart(e, item.task_uid)}
                      onclick={() => selectTask(item)}
                      onkeydown={(e) => {
                        if (e.key === "Enter" || e.key === " ") {
                          e.preventDefault();
                          selectTask(item);
                        }
                      }}
                    >
                      {item.title}
                    </div>
                  {/each}
                </div>
              </div>
            {/if}
          {/each}
        </div>

        <div
          class="tw-cal-unscheduled"
          role="region"
          aria-label={t("task.calendar.unscheduled")}
          data-testid="cal-unscheduled"
          ondragover={handleAllowDrop}
          ondrop={(e) => void handleCalendarDrop(e, null)}
        >
          <span class="tw-cal-unsched-title">
            {t("task.calendar.unscheduled")}
            ({filteredTopTasks.filter((x) => !x.due_date).length})
          </span>
          <div class="tw-cal-unsched-items">
            {#each filteredTopTasks.filter((x) => !x.due_date) as item (item.task_uid)}
              <div
                role="button"
                tabindex="0"
                class="tw-cal-task-pill"
                draggable={canWrite}
                data-testid={`cal-task-${item.task_uid}`}
                ondragstart={(e) => handleTaskDragStart(e, item.task_uid)}
                onclick={() => selectTask(item)}
                onkeydown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    selectTask(item);
                  }
                }}
              >
                {item.title}
              </div>
            {/each}
          </div>
        </div>
      </div>
    {/if}

    <!-- Floating Bottom Batch Action Bar (Menu Glass Tier for crisp contrast) -->
    {#if batchMode && canWrite}
      <div class="tw-batch-bar liquid-glass-menu nk-materialize" data-testid="batch-toolbar">
        <div class="tw-batch-left" data-testid="batch-select-bar">
          <button
            type="button"
            class="nk-btn-ghost tw-sm-btn"
            data-testid="batch-select-all"
            onclick={toggleSelectAllVisible}
          >
            {t("task.batch.select_all")}
          </button>
          <span class="nk-badge nk-badge--accent" data-testid="batch-selected-count">
            {t("task.batch.selected", { count: selectedTaskUids.length })}
          </span>
        </div>

        <div class="tw-batch-actions">
          {#if selectedTaskUids.length > 0}
            <select
              class="nk-input tw-batch-input"
              aria-label={t("task.batch.move")}
              data-testid="batch-move-select"
              bind:value={batchMoveListUid}
            >
              <option value="">{t("task.list.ungrouped")}</option>
              {#each workspace.lists as lst (lst.list_uid)}
                <option value={lst.list_uid}>{lst.name}</option>
              {/each}
            </select>
            <button
              type="button"
              class="nk-button tw-sm-btn"
              disabled={busy}
              data-testid="batch-move-btn"
              onclick={() => void runBatchOp("move_list")}
            >
              {t("task.batch.move")}
            </button>

            <select
              class="nk-input tw-batch-input"
              aria-label={t("task.batch.assign")}
              data-testid="batch-assign-select"
              bind:value={batchAssigneeUid}
            >
              <option value="">{t("task.item.unassigned")}</option>
              {#each workspace.assignables as subj (subj.subject_uid)}
                <option value={subj.subject_uid}>{subj.display_name}</option>
              {/each}
            </select>
            <button
              type="button"
              class="nk-button tw-sm-btn"
              disabled={busy}
              data-testid="batch-assign-btn"
              onclick={() => void runBatchOp("assign")}
            >
              {t("task.batch.assign")}
            </button>

            <input
              class="nk-input tw-batch-input"
              type="date"
              aria-label={t("task.batch.reschedule")}
              data-testid="batch-due-input"
              bind:value={batchDueDate}
            />
            <button
              type="button"
              class="nk-button tw-sm-btn"
              disabled={busy}
              data-testid="batch-reschedule-btn"
              onclick={() => void runBatchOp("reschedule")}
            >
              {t("task.batch.reschedule")}
            </button>

            <input
              class="nk-input tw-batch-input"
              type="text"
              aria-label={t("task.batch.tag")}
              placeholder={t("task.batch.tag")}
              data-testid="batch-tag-input"
              bind:value={batchTagName}
            />
            <button
              type="button"
              class="nk-button tw-sm-btn"
              disabled={busy || !batchTagName.trim()}
              data-testid="batch-tag-btn"
              onclick={() => void runBatchOp("add_tag")}
            >
              {t("task.batch.tag")}
            </button>

            <button
              type="button"
              class="nk-button nk-button-primary tw-sm-btn"
              disabled={busy}
              data-testid="batch-complete-btn"
              onclick={() => void runBatchOp("complete")}
            >
              {t("task.batch.complete")}
            </button>
          {/if}

          <button
            type="button"
            class="nk-icon-btn nk-icon-btn--sm"
            aria-label={tf("tasks.ui.exit_batch_mode")}
            title={tf("tasks.ui.exit_batch_mode")}
            onclick={() => {
              batchMode = false;
              selectedTaskUids = [];
            }}
          >
            <Icon name="close" size={15} />
          </button>
        </div>
      </div>
    {/if}

    <!-- Task Detail Slide-Over Drawer -->
    <TaskDetailDrawer
      t={tf}
      {locale}
      {projectUid}
      task={selectedTask}
      allTasks={workspace.tasks}
      subtasks={selectedSubtasks}
      lists={workspace.lists}
      milestones={workspace.milestones}
      assignables={workspace.assignables}
      {linkedRecords}
      {loadingLinkedRecords}
      {restoreWarnings}
      {canWrite}
      {busy}
      onClose={() => closeDetail(true)}
      onSelectTask={(tk) => selectTask(tk, true)}
      onSaveTask={handleSaveTask}
      onStatusTransition={handleStatusTransition}
      onToggleSubtaskComplete={handleToggleTaskComplete}
      onCancelTask={handleCancelTask}
      onRestoreTask={handleRestoreTask}
      onDeleteTask={handleDeleteTask}
      onAddSubtask={handleAddSubtask}
      onAddDependency={handleAddDependency}
      onRemoveDependency={handleRemoveDependency}
      onOpenLinkedRecord={handleOpenLinkedRecord}
    />

    <!-- Milestones & Recurrences Slide-Over Drawer -->
    <TaskManageDrawer
      bind:open={manageDrawerOpen}
      bind:tab={manageDrawerTab}
      t={tf}
      {locale}
      milestones={workspace.milestones}
      {recurSeries}
      {canWrite}
      {busy}
      onCreateMilestone={handleCreateMilestone}
      onCreateRecurrence={handleCreateRecurrence}
      onSkipRecurrence={handleSkipRecurrence}
      onEditFollowingRecurrence={handleEditFollowingRecurrence}
      onEndRecurrence={handleEndRecurrence}
    />

    <!-- Agent Dispatch Slide-Over Drawer -->
    <SlideDrawer
      bind:open={dispatchOpen}
      title={tf("tasks.dispatch.title")}
      width="38rem"
      testid="agent-dispatch-drawer"
      closeLabel={tf("tasks.ui.close")}
    >
      {#if AgentDispatchComp}
        <AgentDispatchComp
          t={tf}
          {locale}
          {projectUid}
          {canWrite}
          assignables={workspace.assignables}
          onDispatched={() => void loadWorkspace(true)}
        />
      {:else}
        <p class="nk-muted">{tf("ui.state.loading")}</p>
      {/if}
    </SlideDrawer>
  </div>
{/if}

<style>
  .tw-page {
    width: 100%;
    margin: 0 auto;
    display: flex;
    flex-direction: column;
    gap: 1rem;
  }

  .tw-page.is-centered {
    max-width: 74rem;
  }

  .tw-page.is-wide {
    max-width: 100%;
  }

  .tw-banner {
    margin-bottom: 0;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
  }

  .tw-topbar-panel {
    position: relative;
    z-index: 25;
    overflow: visible;
    border-radius: var(--glass-radius-lg, 22px);
  }

  .tw-topbar {
    position: relative;
    z-index: 2;
    padding: 0.55rem 1.05rem;
    border-bottom: none;
  }

  .tw-new-list-btn {
    padding: 0.36rem 0.82rem;
    font-size: 0.84rem;
    border-radius: var(--nk-radius-pill);
  }

  .tw-sm-btn {
    padding: 0.28rem 0.65rem;
    font-size: 0.8rem;
  }

  .tw-pop-stack {
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .tw-pop-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
  }

  .tw-pop-field {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    font-size: 0.78rem;
    color: var(--nk-text-muted);
    font-weight: 500;
  }

  .tw-pop-check {
    display: inline-flex;
    align-items: center;
    gap: 0.45rem;
    font-size: 0.83rem;
    color: var(--nk-text);
    cursor: pointer;
    padding-top: 0.15rem;
  }

  .tw-reset-link {
    font-size: 0.78rem;
    padding: 0;
  }

  .tw-filter-strip {
    position: relative;
    z-index: 1;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
    padding: 0.5rem 1.05rem;
    background: transparent;
    border-top: 1px solid var(--nk-hairline);
    font-size: 0.82rem;
  }

  /* ── List View (Sweeping Liquid Glass Panels per 清单) ── */
  .tw-list-canvas {
    display: flex;
    flex-direction: column;
    gap: 1.05rem;
  }

  .tw-empty-panel {
    padding: 1rem;
  }

  .tw-group-panel {
    display: flex;
    flex-direction: column;
    overflow: visible;
    padding: 0.95rem 1.25rem 1.05rem;
    border-radius: var(--glass-radius-lg, 22px);
  }

  .tw-group-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    padding: 0.15rem 0.15rem 0.45rem;
    border-bottom: 1px solid var(--nk-hairline);
    margin-bottom: 0.25rem;
  }

  .tw-group-toggle {
    display: inline-flex;
    align-items: center;
    gap: 0.45rem;
    border: none;
    background: transparent;
    color: var(--nk-text);
    font: inherit;
    padding: 0.2rem 0.35rem;
    border-radius: var(--nk-radius-sm);
    cursor: pointer;
  }

  .tw-group-toggle:hover {
    background: var(--nk-surface-subtle);
  }

  .tw-group-title {
    margin: 0;
    font-size: 1rem;
    font-weight: 650;
    letter-spacing: -0.015em;
    color: var(--nk-text);
  }

  .tw-group-add-btn {
    opacity: 0.72;
  }

  .tw-group-head:hover .tw-group-add-btn,
  .tw-group-add-btn:focus-visible {
    opacity: 1;
  }

  .tw-group-body {
    display: flex;
    flex-direction: column;
  }

  .tw-rows-ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  .tw-done-block {
    margin-top: 0.35rem;
    padding-top: 0.25rem;
    border-top: 1px dashed var(--nk-hairline);
  }

  .tw-done-toggle {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    border: none;
    background: transparent;
    color: var(--nk-text-muted);
    font: inherit;
    font-size: 0.8rem;
    padding: 0.3rem 0.45rem;
    border-radius: var(--nk-radius-sm);
    cursor: pointer;
  }

  .tw-done-toggle:hover {
    background: var(--nk-surface-subtle);
    color: var(--nk-text);
  }

  .tw-done-ul {
    margin-top: 0.15rem;
    opacity: 0.82;
  }

  /* ── Board View (4 Sweeping Liquid Glass Columns) ────── */
  .tw-board-scroll {
    overflow-x: auto;
    padding-bottom: 0.35rem;
  }

  .tw-board-grid {
    display: grid;
    grid-template-columns: repeat(4, minmax(268px, 1fr));
    gap: 1rem;
    align-items: start;
  }

  .tw-board-col {
    border-radius: var(--glass-radius-lg, 22px);
    padding: 0.85rem 0.9rem 0.95rem;
    min-height: 18rem;
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .tw-board-col-head {
    display: flex;
    align-items: center;
    gap: 0.45rem;
    padding: 0.15rem 0.2rem 0.5rem;
    border-bottom: 1px solid var(--nk-hairline);
  }

  .tw-status-dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    flex-shrink: 0;
  }

  .tw-status-dot.is-todo {
    background: var(--nk-text-muted);
  }

  .tw-status-dot.is-progress {
    background: var(--nk-accent);
  }

  .tw-status-dot.is-blocked {
    background: var(--nk-danger);
  }

  .tw-status-dot.is-done {
    background: var(--nk-success);
  }

  .tw-board-col-title {
    margin: 0;
    font-size: 0.9rem;
    font-weight: 650;
    color: var(--nk-text);
  }

  .tw-board-cards {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }

  /* Rule 3: Inner items inside glass columns stay translucent with hairline separators */
  .tw-board-card {
    position: relative;
    background: var(--nk-surface-subtle);
    border: 1px solid var(--nk-hairline);
    border-radius: var(--nk-radius);
    padding: 0.68rem 0.78rem;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    transition: background 140ms ease, border-color 140ms ease, transform 140ms ease;
  }

  .tw-board-card:hover {
    background: var(--nk-surface-hover);
    border-color: var(--nk-border);
    transform: translateY(-1px);
  }

  .tw-board-card.is-urgent,
  .tw-board-card.is-high {
    padding-left: 0.92rem;
  }

  .tw-board-card.is-urgent::before,
  .tw-board-card.is-high::before {
    content: "";
    position: absolute;
    left: 4px;
    top: 8px;
    bottom: 8px;
    width: 3px;
    border-radius: 999px;
  }

  .tw-board-card.is-urgent::before {
    background: var(--nk-danger);
  }

  .tw-board-card.is-high::before {
    background: var(--nk-warning);
  }

  .tw-card-top {
    display: flex;
    align-items: flex-start;
    gap: 0.45rem;
  }

  .tw-card-check {
    width: 17px;
    height: 17px;
    margin-top: 0.12rem;
    border-radius: 50%;
    border: 1.5px solid var(--nk-border);
    background: transparent;
    color: var(--nk-accent-text);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    cursor: pointer;
    flex-shrink: 0;
  }

  .tw-card-check.is-checked {
    background: var(--nk-accent);
    border-color: var(--nk-accent);
  }

  .tw-card-title {
    border: none;
    background: transparent;
    padding: 0;
    font: inherit;
    font-size: 0.88rem;
    font-weight: 500;
    line-height: 1.4;
    color: var(--nk-text);
    text-align: left;
    cursor: pointer;
    word-break: break-word;
  }

  .tw-card-title:hover {
    color: var(--nk-accent);
  }

  .tw-board-card.is-done .tw-card-title {
    color: var(--nk-text-muted);
    text-decoration: line-through;
  }

  .tw-card-footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.4rem;
  }

  .tw-card-meta-left {
    display: inline-flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.35rem;
  }

  .tw-card-due {
    padding: 0.08rem 0.42rem;
    border-radius: var(--nk-radius-pill);
    background: var(--nk-surface-subtle);
    color: var(--nk-text-muted);
    font-size: 0.72rem;
    font-weight: 500;
  }

  .tw-card-due.is-overdue {
    background: var(--nk-danger-bg);
    color: var(--nk-danger);
    font-weight: 600;
  }

  .tw-card-sub {
    display: inline-flex;
    align-items: center;
    gap: 0.2rem;
    font-size: 0.72rem;
    color: var(--nk-text-muted);
  }

  .tw-card-avatar {
    width: 22px;
    height: 22px;
    border-radius: 50%;
    background: var(--nk-accent-soft);
    color: var(--nk-accent);
    font-size: 0.66rem;
    font-weight: 650;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }

  .tw-board-add {
    margin-top: 0.15rem;
  }

  /* ── Calendar View (Sweeping Liquid Glass Panel) ─────── */
  .tw-cal-wrap {
    padding: 1rem 1.2rem 1.25rem;
    border-radius: var(--glass-radius-lg, 22px);
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }

  .tw-cal-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
  }

  .tw-cal-month-label {
    font-size: 0.98rem;
    min-width: 5.5rem;
    text-align: center;
  }

  .tw-cal-weekdays {
    display: grid;
    grid-template-columns: repeat(7, minmax(0, 1fr));
    gap: 0.35rem;
  }

  .tw-cal-wd {
    text-align: center;
    font-size: 0.76rem;
    font-weight: 600;
    color: var(--nk-text-muted);
    padding-bottom: 0.2rem;
  }

  .tw-cal-grid {
    display: grid;
    grid-template-columns: repeat(7, minmax(0, 1fr));
    gap: 0.35rem;
  }

  /* Rule 3: Transparent calendar cells separated by subtle hairlines */
  .tw-cal-cell {
    min-height: 4.5rem;
    padding: 0.38rem 0.42rem;
    border-radius: var(--nk-radius);
    border: 1px solid var(--nk-hairline);
    background: transparent;
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    transition: background 120ms ease, border-color 120ms ease;
  }

  .tw-cal-cell:hover:not(.is-blank) {
    background: var(--nk-surface-subtle);
  }

  .tw-cal-cell.is-blank {
    background: transparent;
    border-color: transparent;
  }

  .tw-cal-cell.is-today {
    border-color: color-mix(in srgb, var(--nk-accent) 52%, var(--nk-hairline));
    background: color-mix(in srgb, var(--nk-accent-soft) 42%, transparent);
  }

  .tw-cal-day-num {
    font-size: 0.76rem;
    font-weight: 600;
    color: var(--nk-text-muted);
    align-self: flex-start;
  }

  .tw-cal-day-num.is-today {
    background: var(--nk-accent);
    color: var(--nk-accent-text);
    padding: 0.04rem 0.4rem;
    border-radius: var(--nk-radius-pill);
  }

  .tw-cal-pills {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
    min-width: 0;
  }

  .tw-cal-task-pill {
    border: none;
    border-radius: 6px;
    background: var(--nk-accent-soft);
    color: var(--nk-accent);
    font: inherit;
    font-size: 0.75rem;
    font-weight: 500;
    padding: 0.16rem 0.42rem;
    text-align: left;
    cursor: pointer;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 100%;
  }

  .tw-cal-task-pill:hover {
    filter: brightness(1.08);
  }

  .tw-cal-task-pill.is-urgent {
    background: var(--nk-danger-bg);
    color: var(--nk-danger);
  }

  .tw-cal-task-pill.is-done {
    background: var(--nk-surface-subtle);
    color: var(--nk-text-muted);
    text-decoration: line-through;
  }

  .tw-cal-unscheduled {
    padding: 0.65rem 0.85rem;
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
    border: 1px dashed var(--nk-border);
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
  }

  .tw-cal-unsched-title {
    font-size: 0.8rem;
    font-weight: 600;
    color: var(--nk-text-muted);
  }

  .tw-cal-unsched-items {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
  }

  /* ── Floating Batch Action Bar ───────────────────────── */
  .tw-batch-bar {
    position: sticky;
    bottom: 0.85rem;
    z-index: 40;
    padding: 0.62rem 0.9rem;
    border-radius: var(--glass-radius, 16px);
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
  }

  .tw-batch-left,
  .tw-batch-actions {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
  }

  .tw-batch-input {
    width: auto;
    max-width: 9rem;
    padding: 0.28rem 0.5rem;
    font-size: 0.8rem;
  }

  @media (max-width: 720px) {
    .tw-group-panel {
      padding: 0.75rem 0.85rem 0.9rem;
    }

    .tw-cal-cell {
      min-height: 4.2rem;
    }
  }
</style>

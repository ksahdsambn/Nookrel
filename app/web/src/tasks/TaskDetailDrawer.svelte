<script lang="ts">
  import type { Locale } from "../i18n/index";
  import type { TaskLinkedRecordDto } from "../tables/types";
  import ActionMenu, { type ActionMenuItem } from "../ui/ActionMenu.svelte";
  import CommentThread from "../ui/CommentThread.svelte";
  import Icon from "../ui/Icon.svelte";
  import SlideDrawer from "../ui/SlideDrawer.svelte";
  import {
    isTaskOverdue,
    uiText,
    type AssignableSubject,
    type MilestoneItem,
    type TaskItem,
    type TaskListItem,
    type TaskPriority,
    type TaskStatus,
    type Translator,
  } from "./types";

  export interface TaskUpdatePayload {
    title: string;
    description: string;
    list_uid: string | null;
    milestone_uid: string | null;
    priority: TaskPriority;
    assignee_uid: string | null;
    watcher_uids: string[];
    tag_names: string[];
    start_date: string | null;
    due_date: string | null;
  }

  let {
    t,
    locale = "zh-CN",
    projectUid,
    task,
    allTasks = [],
    subtasks = [],
    lists = [],
    milestones = [],
    assignables = [],
    linkedRecords = [],
    loadingLinkedRecords = false,
    restoreWarnings = [],
    canWrite = false,
    busy = false,
    onClose,
    onSelectTask,
    onSaveTask,
    onStatusTransition,
    onToggleSubtaskComplete,
    onCancelTask,
    onRestoreTask,
    onDeleteTask,
    onAddSubtask,
    onAddDependency,
    onRemoveDependency,
    onOpenLinkedRecord,
  }: {
    t: Translator;
    locale?: Locale;
    projectUid: string;
    task: TaskItem | null;
    allTasks?: TaskItem[];
    subtasks?: TaskItem[];
    lists?: TaskListItem[];
    milestones?: MilestoneItem[];
    assignables?: AssignableSubject[];
    linkedRecords?: TaskLinkedRecordDto[];
    loadingLinkedRecords?: boolean;
    restoreWarnings?: string[];
    canWrite?: boolean;
    busy?: boolean;
    onClose: () => void;
    onSelectTask: (task: TaskItem) => void;
    onSaveTask: (taskUid: string, payload: TaskUpdatePayload) => Promise<void>;
    onStatusTransition: (
      taskUid: string,
      target: string,
      extra?: { blocked_reason?: string; blocked_next_step?: string },
    ) => Promise<void>;
    onToggleSubtaskComplete: (subtask: TaskItem) => Promise<void>;
    onCancelTask: (taskUid: string) => Promise<void>;
    onRestoreTask: (taskUid: string) => Promise<void>;
    onDeleteTask: (taskUid: string) => Promise<void>;
    onAddSubtask: (parentTask: TaskItem, title: string) => Promise<boolean>;
    onAddDependency: (taskUid: string, predUid: string) => Promise<boolean>;
    onRemoveDependency: (taskUid: string, predUid: string) => Promise<void>;
    onOpenLinkedRecord: (link: TaskLinkedRecordDto) => void;
  } = $props();

  let editTitle = $state("");
  let editDesc = $state("");
  let editListUid = $state("");
  let editMilestoneUid = $state("");
  let editPriority = $state<TaskPriority>("medium");
  let editAssigneeUid = $state("");
  let editWatcherUids = $state<string[]>([]);
  let editTagsInput = $state("");
  let editStartDate = $state("");
  let editDueDate = $state("");

  let showMoreProps = $state(false);
  let showBlockForm = $state(false);
  let blockReason = $state("");
  let blockNextStep = $state("");
  let newSubtaskTitle = $state("");
  let selectedPredUid = $state("");
  let lastSyncedUid = $state<string | null>(null);
  let lastSyncedVersion = $state<number>(-1);

  $effect(() => {
    if (!task) {
      lastSyncedUid = null;
      lastSyncedVersion = -1;
      showBlockForm = false;
      return;
    }
    if (task.task_uid !== lastSyncedUid || task.version !== lastSyncedVersion) {
      const switchedTask = task.task_uid !== lastSyncedUid;
      lastSyncedUid = task.task_uid;
      lastSyncedVersion = task.version;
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
      if (switchedTask) {
        showBlockForm = false;
        showMoreProps = false;
        newSubtaskTitle = "";
        selectedPredUid = "";
      }
    }
  });

  function parseTagNames(raw: string): string[] {
    return raw
      .split(/[,，]+/)
      .map((s) => s.trim())
      .filter((s) => s.length > 0);
  }

  function buildPayload(): TaskUpdatePayload {
    return {
      title: editTitle.trim() || task?.title || "",
      description: editDesc.trim(),
      list_uid: editListUid || null,
      milestone_uid: editMilestoneUid || null,
      priority: editPriority,
      assignee_uid: editAssigneeUid || null,
      watcher_uids: editWatcherUids,
      tag_names: parseTagNames(editTagsInput),
      start_date: editStartDate || null,
      due_date: editDueDate || null,
    };
  }

  const isDirty = $derived.by(() => {
    if (!task) return false;
    const origTags = task.tags.map((tg) => tg.name).join(", ");
    return (
      editTitle.trim() !== task.title ||
      editDesc.trim() !== task.description.trim() ||
      editTagsInput.trim() !== origTags.trim() ||
      editListUid !== (task.list_uid ?? "") ||
      editMilestoneUid !== (task.milestone_uid ?? "") ||
      editPriority !== task.priority ||
      editAssigneeUid !== (task.assignee_uid ?? "") ||
      editStartDate !== (task.start_date ?? "") ||
      editDueDate !== (task.due_date ?? "") ||
      editWatcherUids.length !== task.watcher_uids.length ||
      editWatcherUids.some((u) => !task.watcher_uids.includes(u))
    );
  });

  const extraPropsCount = $derived.by(() => {
    if (!task) return 0;
    let n = 0;
    if (editStartDate) n++;
    if (editMilestoneUid) n++;
    if (parseTagNames(editTagsInput).length > 0) n++;
    if (editWatcherUids.length > 0) n++;
    if (task.predecessor_uids.length > 0) n++;
    return n;
  });

  const overdue = $derived(
    task ? isTaskOverdue(editDueDate || null, task.status, task.is_cancelled) : false,
  );

  const drawerOpen = $derived(task !== null);

  function taskTitleByUid(uid: string): string {
    return allTasks.find((x) => x.task_uid === uid)?.title ?? uid;
  }

  function parentTask(): TaskItem | null {
    if (!task?.parent_task_uid) return null;
    return allTasks.find((x) => x.task_uid === task.parent_task_uid) ?? null;
  }

  async function commitSave(): Promise<void> {
    if (!task || !canWrite || busy || !editTitle.trim()) return;
    await onSaveTask(task.task_uid, buildPayload());
  }

  async function handleFormSubmit(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    await commitSave();
  }

  async function handleQuickPropertyChange(): Promise<void> {
    if (!task || !canWrite || busy) return;
    await onSaveTask(task.task_uid, buildPayload());
  }

  function toggleWatcher(uid: string): void {
    if (!canWrite) return;
    if (editWatcherUids.includes(uid)) {
      editWatcherUids = editWatcherUids.filter((u) => u !== uid);
    } else {
      editWatcherUids = [...editWatcherUids, uid];
    }
    void handleQuickPropertyChange();
  }

  async function handleSubtaskSubmit(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!task || !newSubtaskTitle.trim() || busy) return;
    const ok = await onAddSubtask(task, newSubtaskTitle.trim());
    if (ok) {
      newSubtaskTitle = "";
    }
  }

  const menuItems = $derived.by((): ActionMenuItem[] => {
    if (!task || !canWrite) return [];
    const items: ActionMenuItem[] = [];
    if (!task.is_cancelled) {
      if (task.status === "todo") {
        items.push({
          id: "start",
          label: t("task.action.start"),
          icon: "arrow-right",
          testid: "btn-start-task",
          onSelect: () => void onStatusTransition(task.task_uid, "in_progress"),
        });
      }
      if (task.status === "blocked") {
        items.push({
          id: "unblock",
          label: t("task.action.unblock"),
          icon: "check-circle",
          testid: "btn-unblock-task",
          onSelect: () => void onStatusTransition(task.task_uid, "unblock"),
        });
      } else {
        if (task.status !== "done") {
          items.push({
            id: "complete",
            label: t("task.action.complete"),
            icon: "check",
            testid: "btn-complete-task",
            onSelect: () => void onStatusTransition(task.task_uid, "done"),
          });
        } else {
          items.push({
            id: "reopen",
            label: t("task.action.reopen"),
            icon: "refresh",
            testid: "btn-reopen-task",
            onSelect: () => void onStatusTransition(task.task_uid, "reopen"),
          });
        }
        items.push({
          id: "block",
          label: t("task.action.block"),
          icon: "alert",
          testid: "btn-open-block-form",
          onSelect: () => {
            showBlockForm = true;
          },
        });
      }
      items.push({
        id: "cancel",
        label: t("task.action.cancel"),
        icon: "archive",
        dividerBefore: true,
        testid: "btn-cancel-task",
        onSelect: () => void onCancelTask(task.task_uid),
      });
    } else {
      items.push({
        id: "restore",
        label: t("task.action.restore"),
        icon: "refresh",
        testid: "btn-restore-task",
        onSelect: () => void onRestoreTask(task.task_uid),
      });
    }

    items.push({
      id: "delete",
      label: t("task.item.delete"),
      icon: "trash",
      danger: true,
      dividerBefore: true,
      testid: "delete-task-btn",
      onSelect: () => void onDeleteTask(task.task_uid),
    });

    return items;
  });

  function statusBadgeClass(st: TaskStatus): string {
    if (st === "done") return "nk-badge--success";
    if (st === "blocked") return "nk-badge--danger";
    if (st === "in_progress") return "nk-badge--accent";
    return "nk-badge--muted";
  }

  function handleStatusSelectChange(ev: Event): void {
    if (!task || !canWrite) return;
    const next = (ev.currentTarget as HTMLSelectElement).value as TaskStatus;
    if (next === task.status) return;
    if (next === "blocked") {
      showBlockForm = true;
      return;
    }
    if (task.status === "blocked") {
      void onStatusTransition(task.task_uid, next === "done" ? "done" : "unblock");
      return;
    }
    if (task.status === "done" && next !== "done") {
      void onStatusTransition(task.task_uid, "reopen");
      return;
    }
    void onStatusTransition(task.task_uid, next);
  }
</script>

<SlideDrawer
  open={drawerOpen}
  title={uiText(locale, "任务详情", "Task details")}
  subtitle={parentTask() ? `${t("task.item.parent")}: ${parentTask()?.title}` : ""}
  width="34rem"
  testid="task-detail-panel"
  closeLabel={t("task.item.close_detail")}
  {onClose}
>
  {#snippet headerActions()}
    {#if task}
      <span class={`nk-badge ${statusBadgeClass(task.status)}`} data-testid="task-detail-status">
        {t(`task.status.${task.status}`)}
      </span>
      {#if task.is_cancelled}
        <span class="nk-badge nk-badge--muted" data-testid="task-detail-cancelled">
          {t("task.status.cancelled")}
        </span>
      {/if}
      {#if canWrite}
        <ActionMenu
          items={menuItems}
          label={uiText(locale, "更多任务操作", "More task actions")}
          compact
          testid="task-detail-more-btn"
          menuTestid="task-detail-more-menu"
        />
      {/if}
    {/if}
  {/snippet}

  {#if task}
    <div class="td-container">
      {#if parentTask()}
        {@const parent = parentTask()}
        {#if parent}
          <button type="button" class="td-parent-crumb" onclick={() => onSelectTask(parent)}>
            <Icon name="arrow-left" size={13} />
            <span>{parent.title}</span>
          </button>
        {/if}
      {/if}

      <form onsubmit={(e) => void handleFormSubmit(e)} data-testid="edit-task-form">
        <!-- Title Header with Big Circular Checkbox -->
        <div class="td-title-row">
          <button
            type="button"
            class={`td-big-check ${task.status === "done" ? "is-checked" : ""} ${task.status === "blocked" ? "is-blocked" : ""}`}
            disabled={!canWrite || busy || task.is_cancelled}
            aria-label={task.status === "done" ? t("task.action.reopen") : t("task.action.complete")}
            title={task.status === "done" ? t("task.action.reopen") : t("task.action.complete")}
            data-testid="detail-toggle-complete"
            onclick={() =>
              void onStatusTransition(
                task.task_uid,
                task.status === "done" ? "reopen" : "done",
              )}
          >
            {#if task.status === "done"}
              <Icon name="check" size={14} strokeWidth={2.6} />
            {/if}
          </button>

          <input
            type="text"
            class={`nk-ghost-input td-title-input ${task.status === "done" || task.is_cancelled ? "is-done" : ""}`}
            aria-label={t("task.item.title")}
            disabled={!canWrite}
            data-testid="edit-task-title"
            bind:value={editTitle}
          />
        </div>

        <!-- Contextual Alerts -->
        {#if task.has_incomplete_predecessors}
          <div class="nk-alert-error td-compact-alert" role="status" data-testid="incomplete-pred-warning">
            {t("task.deps.incomplete_warn")}
          </div>
        {/if}

        {#if restoreWarnings.length > 0}
          <div class="nk-alert-error td-compact-alert" role="status" data-testid="restore-warnings">
            {#each restoreWarnings as warn (warn)}
              <div>
                {warn === "assignee_invalid_cleared"
                  ? t("task.restore.warn_assignee")
                  : t("task.restore.warn_overdue")}
              </div>
            {/each}
          </div>
        {/if}

        {#if task.status === "blocked"}
          <div class="td-blocked-banner" data-testid="blocked-detail-text">
            <div class="td-blocked-copy">
              <strong>{t("task.status.blocked")}</strong>
              {#if task.blocked_reason}
                <span> · {t("task.block.reason")}: {task.blocked_reason}</span>
              {/if}
              {#if task.blocked_next_step}
                <span> · {t("task.block.next_step")}: {task.blocked_next_step}</span>
              {/if}
            </div>
            {#if canWrite && !task.is_cancelled}
              <button
                type="button"
                class="nk-button td-mini-btn"
                disabled={busy}
                onclick={() => void onStatusTransition(task.task_uid, "unblock")}
              >
                {t("task.action.unblock")}
              </button>
            {/if}
          </div>
        {/if}

        {#if task.is_cancelled && canWrite}
          <div class="td-cancelled-banner">
            <span>{t("task.status.cancelled")}</span>
            <button
              type="button"
              class="nk-button nk-button-primary td-mini-btn"
              disabled={busy}
              onclick={() => void onRestoreTask(task.task_uid)}
            >
              {t("task.action.restore")}
            </button>
          </div>
        {/if}

        {#if showBlockForm && canWrite && !task.is_cancelled}
          <div class="td-block-form" data-testid="block-controls">
            <div class="td-block-form-head">
              <strong>{t("task.action.block")}</strong>
              <button
                type="button"
                class="nk-icon-btn nk-icon-btn--sm"
                aria-label={uiText(locale, "关闭", "Close")}
                onclick={() => (showBlockForm = false)}
              >
                <Icon name="close" size={14} />
              </button>
            </div>
            <div class="td-block-inputs">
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
            </div>
            <div class="nk-row" style="justify-content: flex-end;">
              <button
                type="button"
                class="nk-btn-ghost"
                onclick={() => (showBlockForm = false)}
              >
                {uiText(locale, "取消", "Cancel")}
              </button>
              <button
                type="button"
                class="nk-button nk-button-danger td-mini-btn"
                disabled={busy}
                data-testid="btn-block-task"
                onclick={() =>
                  void onStatusTransition(task.task_uid, "blocked", {
                    blocked_reason: blockReason.trim(),
                    blocked_next_step: blockNextStep.trim(),
                  }).then(() => {
                    showBlockForm = false;
                  })}
              >
                {t("task.action.block")}
              </button>
            </div>
          </div>
        {/if}

        <!-- Quiet Tower Horizontal Property Strip -->
        <div class="td-props-grid" data-testid="task-state-bar">
          <label class="td-prop-cell">
            <span class="td-prop-label">
              <Icon name="user" size={13} />
              {t("task.item.assignee")}
            </span>
            <select
              class="td-prop-control"
              disabled={!canWrite || busy}
              data-testid="edit-task-assignee"
              bind:value={editAssigneeUid}
              onchange={() => void handleQuickPropertyChange()}
            >
              <option value="">{t("task.item.unassigned")}</option>
              {#each assignables as subj (subj.subject_uid)}
                <option value={subj.subject_uid}>
                  {subj.display_name}{subj.subject_kind === "agent" ? " (Agent)" : ""}
                </option>
              {/each}
            </select>
          </label>

          <label class={`td-prop-cell ${overdue ? "is-overdue" : ""}`}>
            <span class="td-prop-label">
              <Icon name="calendar" size={13} />
              {t("task.item.due_date")}
            </span>
            <input
              type="date"
              class="td-prop-control"
              disabled={!canWrite || busy}
              data-testid="edit-task-due"
              bind:value={editDueDate}
              onchange={() => void handleQuickPropertyChange()}
            />
          </label>

          <label class="td-prop-cell">
            <span class="td-prop-label">
              <Icon name="flag" size={13} />
              {t("task.item.priority")}
            </span>
            <select
              class="td-prop-control"
              disabled={!canWrite || busy}
              data-testid="edit-task-priority"
              bind:value={editPriority}
              onchange={() => void handleQuickPropertyChange()}
            >
              <option value="low">{t("task.priority.low")}</option>
              <option value="medium">{t("task.priority.medium")}</option>
              <option value="high">{t("task.priority.high")}</option>
              <option value="urgent">{t("task.priority.urgent")}</option>
            </select>
          </label>

          <label class="td-prop-cell">
            <span class="td-prop-label">
              <Icon name="list" size={13} />
              {t("task.list.heading")}
            </span>
            <select
              class="td-prop-control"
              disabled={!canWrite || busy}
              data-testid="edit-task-list"
              bind:value={editListUid}
              onchange={() => void handleQuickPropertyChange()}
            >
              <option value="">{t("task.list.ungrouped")}</option>
              {#each lists as lst (lst.list_uid)}
                <option value={lst.list_uid}>{lst.name}</option>
              {/each}
            </select>
          </label>

          {#if !task.is_cancelled}
            <label class="td-prop-cell">
              <span class="td-prop-label">
                <Icon name="check-circle" size={13} />
                {uiText(locale, "状态", "Status")}
              </span>
              <select
                class="td-prop-control"
                disabled={!canWrite || busy}
                value={task.status}
                data-testid="edit-task-status"
                onchange={handleStatusSelectChange}
              >
                <option value="todo">{t("task.status.todo")}</option>
                <option value="in_progress">{t("task.status.in_progress")}</option>
                <option value="blocked">{t("task.status.blocked")}</option>
                <option value="done">{t("task.status.done")}</option>
              </select>
            </label>
          {/if}
        </div>

        <!-- Collapsible Secondary Properties -->
        <div class="td-more-section">
          <button
            type="button"
            class="td-more-toggle"
            aria-expanded={showMoreProps}
            data-testid="task-more-props-toggle"
            onclick={() => (showMoreProps = !showMoreProps)}
          >
            <Icon name={showMoreProps ? "chevron-down" : "chevron-right"} size={14} />
            <span>{uiText(locale, "更多属性", "More details")}</span>
            {#if extraPropsCount > 0}
              <span class="nk-badge nk-badge--muted">{extraPropsCount}</span>
            {/if}
          </button>

          {#if showMoreProps}
            <div class="td-more-body">
              <div class="td-more-row">
                <label class="td-sub-field">
                  <span>{t("task.item.start_date")}</span>
                  <input
                    type="date"
                    class="nk-input"
                    disabled={!canWrite || busy}
                    data-testid="edit-task-start"
                    bind:value={editStartDate}
                    onchange={() => void handleQuickPropertyChange()}
                  />
                </label>

                <label class="td-sub-field">
                  <span>{t("task.milestone.heading")}</span>
                  <select
                    class="nk-input"
                    disabled={!canWrite || busy}
                    data-testid="edit-task-milestone"
                    bind:value={editMilestoneUid}
                    onchange={() => void handleQuickPropertyChange()}
                  >
                    <option value="">{t("task.milestone.none")}</option>
                    {#each milestones as ms (ms.milestone_uid)}
                      <option value={ms.milestone_uid}>{ms.title}</option>
                    {/each}
                  </select>
                </label>
              </div>

              <label class="td-sub-field">
                <span>{t("task.item.tags")}</span>
                <input
                  type="text"
                  class="nk-input"
                  disabled={!canWrite || busy}
                  placeholder={uiText(locale, "用逗号分隔多个标签", "Comma-separated tags")}
                  data-testid="edit-task-tags"
                  bind:value={editTagsInput}
                />
              </label>

              {#if assignables.length > 0}
                <div class="td-sub-field">
                  <span class="td-field-caption">{t("task.item.watchers")}</span>
                  <div class="td-watcher-chips">
                    {#each assignables as subj (subj.subject_uid)}
                      {@const active = editWatcherUids.includes(subj.subject_uid)}
                      <button
                        type="button"
                        class={`td-chip-toggle ${active ? "is-active" : ""}`}
                        disabled={!canWrite || busy}
                        aria-pressed={active}
                        onclick={() => toggleWatcher(subj.subject_uid)}
                      >
                        {subj.display_name}
                      </button>
                    {/each}
                  </div>
                </div>
              {/if}

              <!-- Predecessor Dependencies -->
              <div class="td-sub-field">
                <span class="td-field-caption">{t("task.deps.heading")}</span>
                {#if task.predecessor_uids.length > 0}
                  <ul class="td-dep-list" data-testid="deps-list">
                    {#each task.predecessor_uids as puid (puid)}
                      <li class="td-dep-item">
                        <span>{taskTitleByUid(puid)}</span>
                        {#if canWrite}
                          <button
                            type="button"
                            class="nk-icon-btn nk-icon-btn--sm"
                            aria-label={t("task.deps.remove")}
                            title={t("task.deps.remove")}
                            disabled={busy}
                            onclick={() => void onRemoveDependency(task.task_uid, puid)}
                          >
                            <Icon name="close" size={13} />
                          </button>
                        {/if}
                      </li>
                    {/each}
                  </ul>
                {/if}
                {#if canWrite}
                  <div class="td-dep-add-row" data-testid="add-dep-form">
                    <select
                      class="nk-input"
                      aria-label={t("task.deps.heading")}
                      data-testid="dep-select"
                      bind:value={selectedPredUid}
                    >
                      <option value="">{uiText(locale, "选择前置任务…", "Select dependency…")}</option>
                      {#each allTasks.filter((x) => x.task_uid !== task.task_uid && !task.predecessor_uids.includes(x.task_uid)) as cand (cand.task_uid)}
                        <option value={cand.task_uid}>{cand.title}</option>
                      {/each}
                    </select>
                    <button
                      type="button"
                      class="nk-button td-mini-btn"
                      disabled={busy || !selectedPredUid}
                      data-testid="add-dep-btn"
                      onclick={() => {
                        if (selectedPredUid) {
                          void onAddDependency(task.task_uid, selectedPredUid).then((ok) => {
                            if (ok) selectedPredUid = "";
                          });
                        }
                      }}
                    >
                      {t("task.deps.add")}
                    </button>
                  </div>
                {/if}
              </div>
            </div>
          {/if}
        </div>

        <hr class="td-divider" />

        <!-- Description -->
        <div class="td-section">
          <label class="td-section-title" for="edit-task-desc">
            {t("task.item.description")}
          </label>
          <textarea
            id="edit-task-desc"
            class="td-desc-input"
            rows="4"
            disabled={!canWrite}
            placeholder={uiText(locale, "添加任务说明或背景信息…", "Add description or notes…")}
            data-testid="edit-task-desc"
            bind:value={editDesc}
          ></textarea>
        </div>

        {#if canWrite && isDirty}
          <div class="td-save-bar">
            <span class="nk-muted">{uiText(locale, "有未保存的更改", "Unsaved changes")}</span>
            <button
              type="submit"
              class="nk-button nk-button-primary td-mini-btn"
              disabled={busy || !editTitle.trim()}
              data-testid="save-task-btn"
            >
              {t("task.item.save")}
            </button>
          </div>
        {/if}
      </form>

      <hr class="td-divider" />

      <!-- Interactive Subtasks Checklist -->
      <section class="td-section">
        <div class="td-section-head">
          <h3 class="td-section-title">
            {t("task.item.subtasks")}
            {#if subtasks.length > 0}
              <span class="nk-badge nk-badge--muted">
                {subtasks.filter((s) => s.status === "done").length}/{subtasks.length}
              </span>
            {/if}
          </h3>
        </div>

        {#if subtasks.length > 0}
          <ul class="td-subtask-list" data-testid="subtasks-list">
            {#each subtasks as sub (sub.task_uid)}
              <li class={`td-subtask-row ${sub.status === "done" ? "is-done" : ""}`}>
                <button
                  type="button"
                  class={`td-sub-check ${sub.status === "done" ? "is-checked" : ""}`}
                  disabled={!canWrite || busy || sub.is_cancelled}
                  aria-label={sub.status === "done" ? t("task.action.reopen") : t("task.action.complete")}
                  onclick={() => void onToggleSubtaskComplete(sub)}
                >
                  {#if sub.status === "done"}
                    <Icon name="check" size={11} strokeWidth={2.5} />
                  {/if}
                </button>
                <button type="button" class="td-sub-title" onclick={() => onSelectTask(sub)}>
                  {sub.title}
                </button>
                {#if sub.assignee_display_name}
                  <span class="nk-muted td-sub-meta">{sub.assignee_display_name}</span>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}

        {#if canWrite}
          <form class="td-subtask-add" onsubmit={(e) => void handleSubtaskSubmit(e)} data-testid="add-subtask-form">
            <Icon name="plus" size={14} />
            <input
              type="text"
              class="td-subtask-input"
              aria-label={t("task.item.subtask_add")}
              placeholder={uiText(locale, "添加子任务，按 Enter 创建…", "Add subtask, press Enter…")}
              data-testid="new-subtask-title"
              disabled={busy}
              bind:value={newSubtaskTitle}
            />
            {#if newSubtaskTitle.trim()}
              <button
                type="submit"
                class="nk-button td-mini-btn"
                disabled={busy}
                data-testid="add-subtask-btn"
              >
                {uiText(locale, "添加", "Add")}
              </button>
            {/if}
          </form>
        {/if}
      </section>

      <!-- Linked Table Records (quiet: only shown when loading or populated) -->
      {#if loadingLinkedRecords || linkedRecords.length > 0}
        <hr class="td-divider" />
        <section class="td-section" data-testid="task-linked-records">
          <h3 class="td-section-title">{uiText(locale, "关联数据记录", "Linked records")}</h3>
          {#if loadingLinkedRecords}
            <p class="nk-muted">{uiText(locale, "加载中…", "Loading…")}</p>
          {:else}
            <ul class="td-dep-list">
              {#each linkedRecords as link (link.link_uid)}
                <li class="td-dep-item">
                  <button
                    type="button"
                    class="nk-button-link"
                    data-testid={`task-linked-record-${link.record_uid}`}
                    onclick={() => onOpenLinkedRecord(link)}
                  >
                    {link.primary_value || link.record_title || link.record_uid}
                  </button>
                  <span class="nk-muted">{link.table_name}</span>
                </li>
              {/each}
            </ul>
          {/if}
        </section>
      {/if}

      <hr class="td-divider" />

      <!-- Comments -->
      <section class="td-section">
        <CommentThread
          {t}
          {projectUid}
          resourceType="task"
          resourceUid={task.task_uid}
          {canWrite}
        />
      </section>
    </div>
  {/if}
</SlideDrawer>

<style>
  .td-container {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
  }

  .td-parent-crumb {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    align-self: flex-start;
    border: none;
    background: transparent;
    color: var(--nk-text-muted);
    font: inherit;
    font-size: 0.8rem;
    padding: 0.15rem 0.3rem;
    margin-bottom: 0.25rem;
    border-radius: var(--nk-radius-sm);
    cursor: pointer;
  }

  .td-parent-crumb:hover {
    background: var(--nk-surface-subtle);
    color: var(--nk-accent);
  }

  .td-title-row {
    display: flex;
    align-items: flex-start;
    gap: 0.6rem;
    margin-bottom: 0.75rem;
  }

  .td-big-check {
    width: 24px;
    height: 24px;
    margin-top: 0.28rem;
    border-radius: 50%;
    border: 1.75px solid var(--nk-border);
    background: transparent;
    color: var(--nk-accent-text);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    cursor: pointer;
    flex-shrink: 0;
    transition: border-color 140ms ease, background 140ms ease, box-shadow 140ms ease, transform 100ms ease;
  }

  .td-big-check:hover:not(:disabled) {
    border-color: var(--nk-accent);
    background: var(--nk-accent-soft);
  }

  .td-big-check.is-checked {
    background: var(--nk-accent);
    border-color: var(--nk-accent);
  }

  .td-big-check.is-blocked {
    border-color: var(--nk-danger);
  }

  .td-title-input {
    font-size: 1.15rem;
    font-weight: 650;
    line-height: 1.35;
    padding: 0.2rem 0.4rem;
  }

  .td-title-input.is-done {
    color: var(--nk-text-muted);
    text-decoration: line-through;
  }

  .td-compact-alert {
    padding: 0.5rem 0.75rem;
    font-size: 0.84rem;
    margin-bottom: 0.65rem;
  }

  .td-blocked-banner,
  .td-cancelled-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.6rem;
    padding: 0.55rem 0.75rem;
    border-radius: var(--nk-radius);
    font-size: 0.84rem;
    margin-bottom: 0.7rem;
  }

  .td-blocked-banner {
    background: var(--nk-danger-bg);
    color: var(--nk-danger);
    border: 1px solid var(--nk-danger-border);
  }

  .td-cancelled-banner {
    background: var(--nk-surface-subtle);
    color: var(--nk-text-muted);
    border: 1px solid var(--nk-hairline);
  }

  .td-blocked-copy {
    min-width: 0;
    line-height: 1.4;
  }

  .td-block-form {
    padding: 0.75rem;
    border-radius: var(--nk-radius);
    border: 1px solid var(--nk-danger-border);
    background: var(--nk-danger-bg);
    margin-bottom: 0.75rem;
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
  }

  .td-block-form-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    color: var(--nk-danger);
    font-size: 0.88rem;
  }

  .td-block-inputs {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 0.5rem;
  }

  .td-props-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 0.45rem;
    margin-bottom: 0.55rem;
  }

  .td-prop-cell {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
    padding: 0.42rem 0.55rem;
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
    border: 1px solid transparent;
    transition: border-color 120ms ease, background 120ms ease;
  }

  .td-prop-cell:hover {
    border-color: var(--nk-hairline);
  }

  .td-prop-cell.is-overdue {
    background: var(--nk-danger-bg);
  }

  .td-prop-cell.is-overdue .td-prop-control,
  .td-prop-cell.is-overdue .td-prop-label {
    color: var(--nk-danger);
  }

  .td-prop-label {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    font-size: 0.73rem;
    color: var(--nk-text-muted);
    font-weight: 500;
  }

  .td-prop-control {
    font: inherit;
    font-size: 0.85rem;
    font-weight: 500;
    color: var(--nk-text);
    background: transparent;
    border: none;
    padding: 0.1rem 0;
    width: 100%;
    outline: none;
    cursor: pointer;
  }

  .td-prop-control option {
    background: var(--nk-option-bg);
    color: var(--nk-text);
  }

  .td-more-section {
    margin-top: 0.25rem;
  }

  .td-more-toggle {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    border: none;
    background: transparent;
    color: var(--nk-text-muted);
    font: inherit;
    font-size: 0.82rem;
    font-weight: 500;
    padding: 0.3rem 0.4rem;
    border-radius: var(--nk-radius-sm);
    cursor: pointer;
  }

  .td-more-toggle:hover {
    background: var(--nk-surface-subtle);
    color: var(--nk-text);
  }

  .td-more-body {
    margin-top: 0.45rem;
    padding: 0.75rem;
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .td-more-row {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 0.55rem;
  }

  .td-sub-field {
    display: flex;
    flex-direction: column;
    gap: 0.28rem;
    font-size: 0.8rem;
    color: var(--nk-text-muted);
    font-weight: 500;
  }

  .td-field-caption {
    font-size: 0.8rem;
    color: var(--nk-text-muted);
    font-weight: 500;
  }

  .td-watcher-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 0.3rem;
  }

  .td-chip-toggle {
    font: inherit;
    font-size: 0.78rem;
    padding: 0.2rem 0.55rem;
    border-radius: var(--nk-radius-pill);
    border: 1px solid var(--nk-hairline);
    background: transparent;
    color: var(--nk-text-muted);
    cursor: pointer;
    transition: background 120ms ease, color 120ms ease, border-color 120ms ease;
  }

  .td-chip-toggle.is-active {
    background: var(--nk-accent-soft);
    border-color: color-mix(in srgb, var(--nk-accent) 40%, transparent);
    color: var(--nk-accent);
    font-weight: 550;
  }

  .td-dep-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
  }

  .td-dep-item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    padding: 0.34rem 0.55rem;
    border-radius: var(--nk-radius-sm);
    background: transparent;
    border-bottom: 1px solid var(--nk-hairline);
    font-size: 0.84rem;
  }

  .td-dep-add-row {
    display: flex;
    align-items: center;
    gap: 0.4rem;
  }

  .td-divider {
    border: none;
    border-top: 1px solid var(--nk-hairline);
    margin: 0.85rem 0;
  }

  .td-section {
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
  }

  .td-section-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .td-section-title {
    margin: 0;
    font-size: 0.84rem;
    font-weight: 600;
    color: var(--nk-text-muted);
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
  }

  .td-desc-input {
    font: inherit;
    font-size: 0.88rem;
    line-height: 1.55;
    width: 100%;
    padding: 0.55rem 0.65rem;
    border-radius: var(--nk-radius);
    border: 1px solid var(--nk-hairline);
    background: var(--nk-input-bg);
    color: var(--nk-text);
    resize: vertical;
    transition: border-color 130ms ease, box-shadow 130ms ease;
  }

  .td-desc-input:focus {
    outline: none;
    border-color: var(--nk-accent);
    box-shadow: 0 0 0 3px var(--nk-accent-soft);
  }

  .td-save-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    margin-top: 0.55rem;
    padding: 0.45rem 0.65rem;
    border-radius: var(--nk-radius);
    background: var(--nk-accent-soft);
  }

  .td-subtask-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
  }

  .td-subtask-row {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    padding: 0.38rem 0.35rem;
    border-bottom: 1px solid var(--nk-hairline);
  }

  .td-subtask-row:last-child {
    border-bottom-color: transparent;
  }

  .td-sub-check {
    width: 17px;
    height: 17px;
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

  .td-sub-check.is-checked {
    background: var(--nk-accent);
    border-color: var(--nk-accent);
  }

  .td-sub-title {
    flex: 1 1 auto;
    border: none;
    background: transparent;
    color: var(--nk-text);
    font: inherit;
    font-size: 0.87rem;
    text-align: left;
    cursor: pointer;
    padding: 0;
  }

  .td-sub-title:hover {
    color: var(--nk-accent);
  }

  .td-subtask-row.is-done .td-sub-title {
    color: var(--nk-text-muted);
    text-decoration: line-through;
  }

  .td-sub-meta {
    font-size: 0.76rem;
    flex-shrink: 0;
  }

  .td-subtask-add {
    display: flex;
    align-items: center;
    gap: 0.45rem;
    padding: 0.35rem 0.5rem;
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
    color: var(--nk-text-muted);
  }

  .td-subtask-input {
    flex: 1 1 auto;
    border: none;
    background: transparent;
    color: var(--nk-text);
    font: inherit;
    font-size: 0.85rem;
    outline: none;
  }

  .td-mini-btn {
    padding: 0.28rem 0.65rem;
    font-size: 0.8rem;
  }

  @media (max-width: 520px) {
    .td-props-grid,
    .td-more-row,
    .td-block-inputs {
      grid-template-columns: 1fr;
    }
  }
</style>

<script lang="ts">
  import type { Locale } from "../i18n/index";
  import Icon from "../ui/Icon.svelte";
  import {
    formatShortDueDate,
    getAvatarInitials,
    isTaskOverdue,
    uiText,
    type TaskItem,
    type Translator,
  } from "./types";

  let {
    task,
    t,
    locale = "zh-CN",
    canWrite = false,
    batchMode = false,
    batchSelected = false,
    active = false,
    busy = false,
    onOpen,
    onToggleComplete,
    onToggleBatchSelect,
  }: {
    task: TaskItem;
    t: Translator;
    locale?: Locale;
    canWrite?: boolean;
    batchMode?: boolean;
    batchSelected?: boolean;
    active?: boolean;
    busy?: boolean;
    onOpen: (task: TaskItem) => void;
    onToggleComplete: (task: TaskItem) => void;
    onToggleBatchSelect: (taskUid: string) => void;
  } = $props();

  const isDone = $derived(task.status === "done");
  const overdue = $derived(isTaskOverdue(task.due_date, task.status, task.is_cancelled));
  const dueLabel = $derived(formatShortDueDate(task.due_date, locale));
  const showPriority = $derived(task.priority === "urgent" || task.priority === "high");
</script>

<li
  class={`tr-row ${isDone ? "is-done" : ""} ${task.is_cancelled ? "is-cancelled" : ""} ${active ? "is-active" : ""}`}
  data-testid={`task-row-${task.task_uid}`}
>
  <div class="tr-left">
    {#if batchMode && canWrite}
      <input
        type="checkbox"
        class="tr-batch-check"
        aria-label={uiText(locale, `选择任务 ${task.title}`, `Select ${task.title}`)}
        checked={batchSelected}
        data-testid={`select-task-${task.task_uid}`}
        onchange={() => onToggleBatchSelect(task.task_uid)}
      />
    {/if}

    <button
      type="button"
      class={`tr-check-circle ${isDone ? "is-checked" : ""} ${task.status === "blocked" ? "is-blocked" : ""} ${task.status === "in_progress" ? "is-progress" : ""}`}
      disabled={!canWrite || busy || task.is_cancelled}
      aria-label={isDone
        ? uiText(locale, `重新打开 ${task.title}`, `Reopen ${task.title}`)
        : uiText(locale, `完成 ${task.title}`, `Complete ${task.title}`)}
      title={isDone ? t("task.action.reopen") : t("task.action.complete")}
      data-testid={`toggle-complete-${task.task_uid}`}
      onclick={(e) => {
        e.stopPropagation();
        onToggleComplete(task);
      }}
    >
      {#if isDone}
        <Icon name="check" size={12} strokeWidth={2.6} />
      {:else if task.status === "in_progress"}
        <span class="tr-progress-dot" aria-hidden="true"></span>
      {/if}
    </button>

    <button
      type="button"
      class="tr-title-btn"
      data-testid={`open-task-${task.task_uid}`}
      onclick={() => onOpen(task)}
    >
      <span class="tr-title-text">{task.title}</span>
    </button>

    <div class="tr-inline-meta">
      {#if task.status === "blocked"}
        <span class="nk-badge nk-badge--danger">{t("task.status.blocked")}</span>
      {/if}
      {#if task.is_cancelled}
        <span class="nk-badge nk-badge--muted">{t("task.status.cancelled")}</span>
      {/if}
      {#if task.agent_exec_state === "awaiting_claim"}
        <span class="nk-badge nk-badge--accent" data-testid={`task-agent-badge-${task.task_uid}`}>
          <Icon name="cpu" size={11} />
          {t("task.item.agent_awaiting")}
        </span>
      {/if}
      {#if task.subtask_count > 0}
        <span
          class="liquid-glass-chip tr-subtask-chip"
          title={`${t("task.item.subtasks")}: ${task.completed_subtask_count}/${task.subtask_count}`}
        >
          <Icon name="list-todo" size={12} />
          <span>{task.completed_subtask_count}/{task.subtask_count}</span>
        </span>
      {/if}
      {#if task.tags.length > 0}
        {#each task.tags.slice(0, 2) as tag (tag.tag_uid)}
          <span class="liquid-glass-chip tr-tag-chip">{tag.name}</span>
        {/each}
        {#if task.tags.length > 2}
          <span class="liquid-glass-chip tr-tag-chip">+{task.tags.length - 2}</span>
        {/if}
      {/if}
    </div>
  </div>

  <div class="tr-right">
    {#if showPriority && !isDone}
      <span
        class={`nk-badge ${task.priority === "urgent" ? "nk-badge--danger" : "nk-badge--warn"}`}
      >
        {t(`task.priority.${task.priority}`)}
      </span>
    {/if}

    {#if dueLabel}
      <span
        class={`liquid-glass-chip tr-due-pill ${overdue ? "is-overdue" : ""}`}
        title={task.due_date ?? undefined}
      >
        {dueLabel}
      </span>
    {/if}

    {#if task.assignee_display_name}
      <span
        class="tr-assignee"
        title={task.assignee_display_name}
        data-testid={`task-assignee-${task.task_uid}`}
      >
        {#if task.assignee_kind === "agent"}
          <span class="tr-avatar tr-avatar--agent" aria-hidden="true">
            <Icon name="cpu" size={11} />
          </span>
        {:else}
          <span class="tr-avatar" aria-hidden="true">
            {getAvatarInitials(task.assignee_display_name)}
          </span>
        {/if}
        <span class="tr-assignee-name">{task.assignee_display_name}</span>
      </span>
    {/if}
  </div>
</li>

<style>
  .tr-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    min-height: 44px;
    padding: 0.45rem 0.65rem;
    border-bottom: 1px solid var(--nk-hairline);
    background: transparent;
    transition: background 110ms ease;
  }

  .tr-row:last-child {
    border-bottom-color: transparent;
  }

  .tr-row:hover {
    background: var(--nk-surface-subtle);
    border-radius: var(--nk-radius-sm);
  }

  .tr-row.is-active {
    background: var(--nk-accent-soft);
    border-radius: var(--nk-radius-sm);
  }

  .tr-left {
    display: flex;
    align-items: center;
    gap: 0.55rem;
    flex: 1 1 auto;
    min-width: 0;
  }

  .tr-batch-check {
    width: 15px;
    height: 15px;
    accent-color: var(--nk-accent);
    cursor: pointer;
    flex-shrink: 0;
  }

  .tr-check-circle {
    width: 19px;
    height: 19px;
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
    transition:
      border-color 140ms ease,
      background 140ms ease,
      box-shadow 140ms ease,
      transform 100ms ease;
  }

  .tr-check-circle:hover:not(:disabled) {
    border-color: var(--nk-accent);
    background: var(--nk-accent-soft);
  }

  .tr-check-circle:active:not(:disabled) {
    transform: scale(0.9);
  }

  .tr-check-circle:disabled {
    opacity: 0.45;
    cursor: default;
  }

  .tr-check-circle.is-checked {
    background: var(--nk-accent);
    border-color: var(--nk-accent);
    color: var(--nk-accent-text);
    box-shadow: 0 0 10px var(--nk-accent-soft);
  }

  .tr-check-circle.is-checked:hover:not(:disabled) {
    background: var(--nk-accent-hover);
    border-color: var(--nk-accent-hover);
  }

  .tr-check-circle.is-blocked {
    border-color: var(--nk-danger);
  }

  .tr-check-circle.is-progress {
    border-color: var(--nk-accent);
  }

  .tr-progress-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--nk-accent);
  }

  .tr-title-btn {
    border: none;
    background: transparent;
    padding: 0.1rem 0;
    margin: 0;
    font: inherit;
    font-size: 0.91rem;
    font-weight: 450;
    color: var(--nk-text);
    text-align: left;
    cursor: pointer;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .tr-title-btn:hover .tr-title-text {
    color: var(--nk-accent);
  }

  .tr-row.is-done .tr-title-text,
  .tr-row.is-cancelled .tr-title-text {
    color: var(--nk-text-muted);
    text-decoration: line-through;
  }

  .tr-inline-meta {
    display: inline-flex;
    align-items: center;
    gap: 0.32rem;
    flex-shrink: 0;
  }

  .tr-subtask-chip {
    gap: 0.22rem;
    padding: 0.06rem 0.44rem;
    font-size: 0.72rem;
    color: var(--nk-text-muted);
  }

  .tr-tag-chip {
    padding: 0.05rem 0.44rem;
    color: var(--nk-text-muted);
    font-size: 0.71rem;
    max-width: 6.5rem;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .tr-right {
    display: inline-flex;
    align-items: center;
    gap: 0.45rem;
    flex-shrink: 0;
  }

  .tr-due-pill {
    padding: 0.1rem 0.5rem;
    font-size: 0.74rem;
    font-weight: 500;
    color: var(--nk-text-muted);
    white-space: nowrap;
  }

  .tr-due-pill.is-overdue {
    background: var(--nk-danger-bg);
    border-color: var(--nk-danger-border);
    color: var(--nk-danger);
    font-weight: 600;
  }

  .tr-assignee {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    max-width: 7.5rem;
  }

  .tr-avatar {
    width: 22px;
    height: 22px;
    border-radius: 50%;
    background: var(--nk-accent-soft);
    color: var(--nk-accent);
    font-size: 0.68rem;
    font-weight: 650;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }

  .tr-avatar--agent {
    background: var(--nk-surface-subtle);
    color: var(--nk-text-muted);
    border: 1px solid var(--nk-hairline);
  }

  .tr-assignee-name {
    font-size: 0.78rem;
    color: var(--nk-text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  @media (max-width: 640px) {
    .tr-row {
      flex-wrap: wrap;
      gap: 0.35rem;
    }

    .tr-assignee-name {
      display: none;
    }
  }
</style>

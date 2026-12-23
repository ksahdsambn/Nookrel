<script lang="ts">
  import { tick } from "svelte";
  import type { Locale } from "../i18n/index";
  import Icon from "../ui/Icon.svelte";
  import {
    uiText,
    type AssignableSubject,
    type QuickCreateTaskPayload,
    type TaskPriority,
    type TaskStatus,
    type Translator,
  } from "./types";

  let {
    t,
    locale = "zh-CN",
    listUid = null,
    defaultStatus = "todo",
    assignables = [],
    busy = false,
    compact = false,
    autoOpen = false,
    testidPrefix = "quick-add",
    onCreate,
    onCancel,
  }: {
    t: Translator;
    locale?: Locale;
    listUid?: string | null;
    defaultStatus?: TaskStatus;
    assignables?: AssignableSubject[];
    busy?: boolean;
    compact?: boolean;
    autoOpen?: boolean;
    testidPrefix?: string;
    onCreate: (payload: QuickCreateTaskPayload) => Promise<boolean>;
    onCancel?: () => void;
  } = $props();

  let expanded = $state(false);
  let title = $state("");
  let assigneeUid = $state("");
  let dueDate = $state("");
  let priority = $state<TaskPriority>("medium");
  let inputEl = $state<HTMLInputElement | null>(null);

  $effect(() => {
    if (autoOpen && !expanded) {
      expanded = true;
      void tick().then(() => inputEl?.focus());
    }
  });

  export function openAndFocus(): void {
    expanded = true;
    void tick().then(() => inputEl?.focus());
  }

  function collapse(): void {
    expanded = false;
    title = "";
    assigneeUid = "";
    dueDate = "";
    priority = "medium";
    onCancel?.();
  }

  async function handleSubmit(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    const clean = title.trim();
    if (!clean || busy) return;
    const ok = await onCreate({
      title: clean,
      list_uid: listUid,
      assignee_uid: assigneeUid || null,
      due_date: dueDate || null,
      priority,
      status: defaultStatus,
    });
    if (ok) {
      title = "";
      assigneeUid = "";
      dueDate = "";
      priority = "medium";
      await tick();
      inputEl?.focus();
    }
  }

  function handleKeyDown(ev: KeyboardEvent): void {
    if (ev.key === "Escape") {
      ev.preventDefault();
      collapse();
    }
  }
</script>

{#if !expanded}
  <button
    type="button"
    class={`tqa-trigger ${compact ? "is-compact" : ""}`}
    data-testid={`${testidPrefix}-trigger`}
    onclick={openAndFocus}
  >
    <Icon name="plus" size={14} />
    <span>{uiText(locale, "点击添加任务", "Add a task")}</span>
  </button>
{:else}
  <form
    class={`tqa-composer ${compact ? "is-compact" : ""}`}
    data-testid={`${testidPrefix}-form`}
    onsubmit={(e) => void handleSubmit(e)}
  >
    <div class="tqa-input-row">
      <span class="tqa-circle-hint" aria-hidden="true"></span>
      <input
        bind:this={inputEl}
        type="text"
        class="tqa-title-input"
        placeholder={uiText(locale, "输入任务标题，按 Enter 快速添加…", "Task title, press Enter to add…")}
        aria-label={t("task.item.title")}
        data-testid={`${testidPrefix}-title`}
        disabled={busy}
        bind:value={title}
        onkeydown={handleKeyDown}
      />
    </div>

    <div class="tqa-footer">
      <div class="tqa-pills">
        {#if assignables.length > 0}
          <label class="tqa-pill" title={t("task.item.assignee")}>
            <Icon name="user" size={13} />
            <select
              class="tqa-pill-select"
              aria-label={t("task.item.assignee")}
              data-testid={`${testidPrefix}-assignee`}
              disabled={busy}
              bind:value={assigneeUid}
            >
              <option value="">{uiText(locale, "负责人", "Assignee")}</option>
              {#each assignables as subj (subj.subject_uid)}
                <option value={subj.subject_uid}>
                  {subj.display_name}{subj.subject_kind === "agent" ? " (Agent)" : ""}
                </option>
              {/each}
            </select>
          </label>
        {/if}

        <label class="tqa-pill" title={t("task.item.due_date")}>
          <Icon name="calendar" size={13} />
          <input
            type="date"
            class="tqa-pill-date"
            aria-label={t("task.item.due_date")}
            data-testid={`${testidPrefix}-due`}
            disabled={busy}
            bind:value={dueDate}
          />
        </label>

        <label
          class={`tqa-pill ${priority === "urgent" ? "is-danger" : priority === "high" ? "is-warn" : ""}`}
          title={t("task.item.priority")}
        >
          <Icon name="flag" size={13} />
          <select
            class="tqa-pill-select"
            aria-label={t("task.item.priority")}
            data-testid={`${testidPrefix}-priority`}
            disabled={busy}
            bind:value={priority}
          >
            <option value="low">{t("task.priority.low")}</option>
            <option value="medium">{uiText(locale, "优先级", "Priority")}</option>
            <option value="high">{t("task.priority.high")}</option>
            <option value="urgent">{t("task.priority.urgent")}</option>
          </select>
        </label>
      </div>

      <div class="tqa-actions">
        <button
          type="button"
          class="nk-btn-ghost tqa-cancel-btn"
          disabled={busy}
          onclick={collapse}
        >
          {uiText(locale, "取消", "Cancel")}
        </button>
        <button
          type="submit"
          class="nk-button nk-button-primary tqa-submit-btn"
          disabled={busy || !title.trim()}
          data-testid={`${testidPrefix}-submit`}
        >
          {uiText(locale, "添加", "Add")}
        </button>
      </div>
    </div>
  </form>
{/if}

<style>
  .tqa-trigger {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 0.45rem;
    padding: 0.55rem 0.75rem 0.55rem 1.85rem;
    border: none;
    border-radius: var(--nk-radius);
    background: transparent;
    color: var(--nk-text-muted);
    font: inherit;
    font-size: 0.86rem;
    text-align: left;
    cursor: pointer;
    transition: background 120ms ease, color 120ms ease;
  }

  .tqa-trigger.is-compact {
    padding: 0.45rem 0.6rem;
    font-size: 0.82rem;
  }

  .tqa-trigger:hover {
    background: var(--nk-surface-subtle);
    color: var(--nk-accent);
  }

  .tqa-composer {
    margin: 0.35rem 0 0.5rem;
    padding: 0.65rem 0.8rem;
    border: 1px solid color-mix(in srgb, var(--nk-accent) 44%, var(--nk-hairline));
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }

  .tqa-composer.is-compact {
    padding: 0.55rem 0.6rem;
    margin: 0.25rem 0 0;
  }

  .tqa-input-row {
    display: flex;
    align-items: center;
    gap: 0.55rem;
  }

  .tqa-circle-hint {
    width: 17px;
    height: 17px;
    border-radius: 50%;
    border: 1.5px dashed var(--nk-border);
    flex-shrink: 0;
  }

  .tqa-title-input {
    flex: 1 1 auto;
    min-width: 0;
    border: none;
    background: transparent;
    color: var(--nk-text);
    font: inherit;
    font-size: 0.9rem;
    padding: 0.15rem 0;
    outline: none;
  }

  .tqa-title-input::placeholder {
    color: var(--nk-text-muted);
    opacity: 0.72;
  }

  .tqa-footer {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.45rem;
    padding-top: 0.4rem;
    border-top: 1px solid var(--nk-hairline);
  }

  .tqa-pills {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.3rem;
  }

  .tqa-pill {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
    padding: 0.16rem 0.45rem;
    border-radius: var(--nk-radius-pill);
    background: var(--nk-surface-subtle);
    color: var(--nk-text-muted);
    font-size: 0.78rem;
    cursor: pointer;
    transition: background 120ms ease, color 120ms ease;
  }

  .tqa-pill:hover {
    background: var(--nk-surface-hover);
    color: var(--nk-text);
  }

  .tqa-pill.is-danger {
    background: var(--nk-danger-bg);
    color: var(--nk-danger);
  }

  .tqa-pill.is-warn {
    background: var(--nk-warning-bg);
    color: var(--nk-warning);
  }

  .tqa-pill-select,
  .tqa-pill-date {
    border: none;
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: 0.78rem;
    cursor: pointer;
    outline: none;
    max-width: 7.5rem;
  }

  .tqa-pill-select option {
    background: var(--nk-option-bg);
    color: var(--nk-text);
  }

  .tqa-actions {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    margin-left: auto;
  }

  .tqa-cancel-btn {
    padding: 0.26rem 0.55rem;
    font-size: 0.8rem;
  }

  .tqa-submit-btn {
    padding: 0.26rem 0.72rem;
    font-size: 0.8rem;
  }
</style>

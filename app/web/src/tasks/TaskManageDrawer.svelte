<script lang="ts">
  import type { Locale } from "../i18n/index";
  import Icon from "../ui/Icon.svelte";
  import SlideDrawer from "../ui/SlideDrawer.svelte";
  import {
    uiText,
    type MilestoneItem,
    type RecurrenceSeriesItem,
    type Translator,
  } from "./types";

  let {
    open = $bindable(false),
    tab = $bindable<"milestones" | "recurrences">("milestones"),
    t,
    locale = "zh-CN",
    milestones = [],
    recurSeries = [],
    canWrite = false,
    busy = false,
    onCreateMilestone,
    onCreateRecurrence,
    onSkipRecurrence,
    onEditFollowingRecurrence,
    onEndRecurrence,
  }: {
    open?: boolean;
    tab?: "milestones" | "recurrences";
    t: Translator;
    locale?: Locale;
    milestones?: MilestoneItem[];
    recurSeries?: RecurrenceSeriesItem[];
    canWrite?: boolean;
    busy?: boolean;
    onCreateMilestone: (title: string, dueDate: string | null) => Promise<boolean>;
    onCreateRecurrence: (payload: {
      title: string;
      frequency: "daily" | "weekly" | "monthly" | "custom_days";
      interval_value: number;
      schedule_mode: "fixed_date" | "after_completion";
      first_due_date: string;
    }) => Promise<boolean>;
    onSkipRecurrence: (seriesUid: string) => Promise<void>;
    onEditFollowingRecurrence: (seriesUid: string, title: string) => Promise<boolean>;
    onEndRecurrence: (seriesUid: string) => Promise<void>;
  } = $props();

  // Milestone form
  let newMilestoneTitle = $state("");
  let newMilestoneDue = $state("");

  // Recurrence form
  let recurTitle = $state("");
  let recurFreq = $state<"daily" | "weekly" | "monthly" | "custom_days">("weekly");
  let recurInterval = $state(1);
  let recurMode = $state<"fixed_date" | "after_completion">("fixed_date");
  let recurFirstDue = $state(new Date().toISOString().slice(0, 10));
  let editingSeriesUid = $state<string | null>(null);
  let recurEditTitle = $state("");

  async function submitMilestone(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!newMilestoneTitle.trim() || busy) return;
    const ok = await onCreateMilestone(newMilestoneTitle.trim(), newMilestoneDue || null);
    if (ok) {
      newMilestoneTitle = "";
      newMilestoneDue = "";
    }
  }

  async function submitRecurrence(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!recurTitle.trim() || !recurFirstDue || busy) return;
    const ok = await onCreateRecurrence({
      title: recurTitle.trim(),
      frequency: recurFreq,
      interval_value: Number(recurInterval) || 1,
      schedule_mode: recurMode,
      first_due_date: recurFirstDue,
    });
    if (ok) {
      recurTitle = "";
    }
  }

  async function submitEditFollowing(seriesUid: string): Promise<void> {
    if (!recurEditTitle.trim() || busy) return;
    const ok = await onEditFollowingRecurrence(seriesUid, recurEditTitle.trim());
    if (ok) {
      editingSeriesUid = null;
      recurEditTitle = "";
    }
  }
</script>

<SlideDrawer
  bind:open
  title={tab === "milestones" ? t("task.milestone.heading") : t("task.recur.heading")}
  width="32rem"
  testid="task-manage-drawer"
  closeLabel={uiText(locale, "关闭", "Close")}
>
  <div class="tm-tabs nk-pill-tabs" role="tablist" aria-label={uiText(locale, "计划管理", "Planning tools")}>
    <button
      type="button"
      role="tab"
      class={`nk-pill-tab ${tab === "milestones" ? "is-active" : ""}`}
      aria-selected={tab === "milestones"}
      data-testid="manage-tab-milestones"
      onclick={() => (tab = "milestones")}
    >
      <Icon name="flag" size={14} />
      <span>{t("task.milestone.heading")}</span>
      {#if milestones.length > 0}
        <span class="nk-badge nk-badge--muted">{milestones.length}</span>
      {/if}
    </button>
    <button
      type="button"
      role="tab"
      class={`nk-pill-tab ${tab === "recurrences" ? "is-active" : ""}`}
      aria-selected={tab === "recurrences"}
      data-testid="manage-tab-recurrences"
      onclick={() => (tab = "recurrences")}
    >
      <Icon name="repeat" size={14} />
      <span>{t("task.recur.heading")}</span>
      {#if recurSeries.length > 0}
        <span class="nk-badge nk-badge--muted">{recurSeries.length}</span>
      {/if}
    </button>
  </div>

  {#if tab === "milestones"}
    <section class="tm-section">
      {#if canWrite}
        <form class="tm-form-box" onsubmit={(e) => void submitMilestone(e)} data-testid="create-milestone-form">
          <div class="tm-form-row">
            <input
              class="nk-input"
              type="text"
              aria-label={t("task.milestone.new_placeholder")}
              placeholder={t("task.milestone.new_placeholder")}
              data-testid="new-milestone-title"
              bind:value={newMilestoneTitle}
            />
            <input
              class="nk-input tm-date-input"
              type="date"
              aria-label={t("task.item.due_date")}
              data-testid="new-milestone-due"
              bind:value={newMilestoneDue}
            />
          </div>
          <div class="nk-row" style="justify-content: flex-end;">
            <button
              type="submit"
              class="nk-button nk-button-primary"
              disabled={busy || !newMilestoneTitle.trim()}
              data-testid="create-milestone-btn"
            >
              <Icon name="plus" size={14} />
              {t("task.milestone.create")}
            </button>
          </div>
        </form>
      {/if}

      {#if milestones.length === 0}
        <div class="nk-empty-state">
          <Icon name="flag" size={24} />
          <p class="nk-empty-state-title">{uiText(locale, "还没有里程碑", "No milestones yet")}</p>
          <p class="nk-empty-state-desc">
            {uiText(locale, "用里程碑标记关键交付节点，方便跟踪项目进度。", "Group key deliverables under milestones to track progress.")}
          </p>
        </div>
      {:else}
        <ul class="nk-list" data-testid="milestones-list">
          {#each milestones as ms (ms.milestone_uid)}
            <li class="nk-list-item">
              <div class="tm-ms-title">
                <Icon name="flag" size={14} />
                <strong>{ms.title}</strong>
              </div>
              {#if ms.due_date}
                <span class="nk-badge nk-badge--muted">{ms.due_date}</span>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {:else}
    <section class="tm-section" data-testid="recurrence-panel">
      {#if canWrite}
        <form class="tm-form-box" onsubmit={(e) => void submitRecurrence(e)} data-testid="create-recur-form">
          <div class="nk-field" style="margin-bottom: 0;">
            <label for="tm-recur-title">{t("task.item.title")}</label>
            <input
              id="tm-recur-title"
              class="nk-input"
              type="text"
              placeholder={uiText(locale, "例如：每周例会整理", "e.g. Weekly sync notes")}
              data-testid="recur-title-input"
              bind:value={recurTitle}
            />
          </div>

          <div class="tm-recur-grid">
            <label class="tm-mini-field">
              <span>{uiText(locale, "频率", "Frequency")}</span>
              <select
                class="nk-input"
                data-testid="recur-freq-select"
                bind:value={recurFreq}
              >
                <option value="daily">{t("task.recur.daily")}</option>
                <option value="weekly">{t("task.recur.weekly")}</option>
                <option value="monthly">{t("task.recur.monthly")}</option>
                <option value="custom_days">{t("task.recur.custom_days")}</option>
              </select>
            </label>

            <label class="tm-mini-field">
              <span>{t("task.recur.interval")}</span>
              <input
                class="nk-input"
                type="number"
                min="1"
                data-testid="recur-interval-input"
                bind:value={recurInterval}
              />
            </label>

            <label class="tm-mini-field">
              <span>{uiText(locale, "排期方式", "Schedule")}</span>
              <select
                class="nk-input"
                data-testid="recur-mode-select"
                bind:value={recurMode}
              >
                <option value="fixed_date">{t("task.recur.fixed_date")}</option>
                <option value="after_completion">{t("task.recur.after_completion")}</option>
              </select>
            </label>

            <label class="tm-mini-field">
              <span>{uiText(locale, "首次截止", "First due")}</span>
              <input
                class="nk-input"
                type="date"
                data-testid="recur-first-due"
                bind:value={recurFirstDue}
              />
            </label>
          </div>

          <div class="nk-row" style="justify-content: flex-end;">
            <button
              type="submit"
              class="nk-button nk-button-primary"
              disabled={busy || !recurTitle.trim() || !recurFirstDue}
              data-testid="recur-create-btn"
            >
              <Icon name="plus" size={14} />
              {t("task.recur.create")}
            </button>
          </div>
        </form>
      {/if}

      {#if recurSeries.length === 0}
        <div class="nk-empty-state">
          <Icon name="repeat" size={24} />
          <p class="nk-empty-state-title">{uiText(locale, "暂无重复规则", "No recurring rules")}</p>
          <p class="nk-empty-state-desc">
            {uiText(locale, "为周期性工作设置自动重复，省去手动创建。", "Automate periodic tasks without recreating them manually.")}
          </p>
        </div>
      {:else}
        <ul class="nk-list" data-testid="recur-list">
          {#each recurSeries as s (s.series_uid)}
            <li class="nk-list-item tm-recur-card" data-testid={`recur-row-${s.series_uid}`}>
              <div class="tm-recur-head">
                <div class="tm-recur-meta">
                  <strong>{s.title}</strong>
                  <span class="nk-muted">
                    {t(`task.recur.${s.frequency}`)} · {t(`task.recur.${s.schedule_mode}`)}
                  </span>
                </div>
                {#if s.status === "ended"}
                  <span class="nk-badge nk-badge--muted" data-testid={`recur-ended-${s.series_uid}`}>
                    {t("task.recur.ended")}
                  </span>
                {:else if s.next_due_date}
                  <span class="nk-badge nk-badge--accent" data-testid={`recur-next-${s.series_uid}`}>
                    {t("task.recur.next_due")}: {s.next_due_date}
                  </span>
                {/if}
              </div>

              {#if canWrite && s.status === "active"}
                <div class="tm-recur-actions">
                  <button
                    type="button"
                    class="nk-btn-ghost tm-act-btn"
                    disabled={busy}
                    data-testid={`recur-skip-${s.series_uid}`}
                    onclick={() => void onSkipRecurrence(s.series_uid)}
                  >
                    {t("task.recur.skip_once")}
                  </button>
                  <button
                    type="button"
                    class="nk-btn-ghost tm-act-btn"
                    disabled={busy}
                    onclick={() => {
                      if (editingSeriesUid === s.series_uid) {
                        editingSeriesUid = null;
                      } else {
                        editingSeriesUid = s.series_uid;
                        recurEditTitle = s.title;
                      }
                    }}
                  >
                    {t("task.recur.edit_following")}
                  </button>
                  <button
                    type="button"
                    class="nk-btn-ghost tm-act-btn is-danger"
                    disabled={busy}
                    data-testid={`recur-end-${s.series_uid}`}
                    onclick={() => void onEndRecurrence(s.series_uid)}
                  >
                    {t("task.recur.end_series")}
                  </button>
                </div>

                {#if editingSeriesUid === s.series_uid}
                  <div class="tm-edit-row">
                    <input
                      class="nk-input"
                      type="text"
                      aria-label={t("task.recur.edit_following")}
                      placeholder={t("task.recur.edit_following")}
                      data-testid={`recur-edit-input-${s.series_uid}`}
                      bind:value={recurEditTitle}
                    />
                    <button
                      type="button"
                      class="nk-button nk-button-primary"
                      disabled={busy || !recurEditTitle.trim()}
                      data-testid={`recur-edit-btn-${s.series_uid}`}
                      onclick={() => void submitEditFollowing(s.series_uid)}
                    >
                      {uiText(locale, "保存", "Save")}
                    </button>
                  </div>
                {/if}
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {/if}
</SlideDrawer>

<style>
  .tm-tabs {
    margin-bottom: 1rem;
    padding-bottom: 0.65rem;
    border-bottom: 1px solid var(--nk-hairline);
  }

  .tm-section {
    display: flex;
    flex-direction: column;
    gap: 0.9rem;
  }

  .tm-form-box {
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
    padding: 0.85rem;
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
    border: 1px solid var(--nk-hairline);
  }

  .tm-form-row {
    display: flex;
    gap: 0.5rem;
    flex-wrap: wrap;
  }

  .tm-date-input {
    width: auto;
    min-width: 9.5rem;
  }

  .tm-ms-title {
    display: inline-flex;
    align-items: center;
    gap: 0.45rem;
    color: var(--nk-text);
  }

  .tm-recur-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 0.55rem;
  }

  .tm-mini-field {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    font-size: 0.78rem;
    color: var(--nk-text-muted);
    font-weight: 500;
  }

  .tm-recur-card {
    flex-direction: column;
    align-items: stretch;
    gap: 0.5rem;
  }

  .tm-recur-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 0.5rem;
  }

  .tm-recur-meta {
    display: flex;
    flex-direction: column;
    gap: 0.15rem;
    min-width: 0;
  }

  .tm-recur-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.25rem;
  }

  .tm-act-btn {
    padding: 0.22rem 0.5rem;
    font-size: 0.78rem;
  }

  .tm-act-btn.is-danger {
    color: var(--nk-danger);
  }

  .tm-edit-row {
    display: flex;
    align-items: center;
    gap: 0.45rem;
  }
</style>

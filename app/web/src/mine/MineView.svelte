<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest } from "../api/client";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface MineTaskItem {
    task_uid: string;
    project_uid: string;
    project_name: string;
    title: string;
    status: string;
    priority: string;
    due_date: string | null;
    version: number;
    is_subtask: boolean;
    parent_task_uid: string | null;
    parent_title: string | null;
  }

  interface MineFavoriteItem {
    project_uid: string;
    project_name: string;
    accessible: boolean;
    invalid_reason: string | null;
  }

  interface MineRecentItem {
    project_uid: string;
    project_name: string;
    last_visited_at_ms: number;
  }

  interface MineMentionItem {
    comment_uid: string;
    project_uid: string;
    project_name: string;
    resource_type: string;
    resource_uid: string;
    author_name: string;
    body_excerpt: string;
    created_at_ms: number;
  }

  interface MineCounts {
    today: number;
    overdue: number;
    due_soon: number;
    assigned_to_me: number;
    my_subtasks: number;
    created_by_me: number;
    completed_by_me: number;
    favorites_accessible: number;
    favorites_invalid: number;
    recent_visits: number;
    mentions: number;
  }

  interface MineWorkspace {
    default_home: "projects" | "mine";
    due_soon_days: number;
    counts: MineCounts;
    today: MineTaskItem[];
    overdue: MineTaskItem[];
    due_soon: MineTaskItem[];
    assigned_to_me: MineTaskItem[];
    my_subtasks: MineTaskItem[];
    created_by_me: MineTaskItem[];
    completed_by_me: MineTaskItem[];
    favorites: MineFavoriteItem[];
    recent_visits: MineRecentItem[];
    mentions: MineMentionItem[];
  }

  interface MineAiSessionItem {
    session_uid: string;
    project_uid: string;
    title: string;
    model_uid: string | null;
    purpose: string;
    draft_text: string;
    updated_at_ms: number;
  }

  let {
    t,
    onSetDefaultHome,
    onNavigate,
    onResumeAiSession,
  }: {
    t: Translator;
    onSetDefaultHome: (home: "projects" | "mine") => Promise<void>;
    onNavigate: (path: string) => void;
    onResumeAiSession?: (sessionUid: string) => void;
  } = $props();

  let data = $state<MineWorkspace | null>(null);
  let aiSessions = $state<MineAiSessionItem[]>([]);
  let loading = $state(true);
  let errMsg = $state<string | null>(null);
  let activeTab = $state<
    "today" | "overdue" | "due_soon" | "assigned" | "subtasks" | "created" | "done"
  >("assigned");

  async function loadMine(): Promise<void> {
    loading = true;
    errMsg = null;
    try {
      data = await apiRequest<MineWorkspace>("/api/v1/mine");
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    } finally {
      loading = false;
    }
    try {
      const res = await apiRequest<{ sessions: MineAiSessionItem[] }>("/api/v1/ai/sessions");
      aiSessions = res.sessions ?? [];
    } catch {
      aiSessions = [];
    }
  }

  function handleResumeAiSession(sessionUid: string): void {
    onResumeAiSession?.(sessionUid);
  }

  async function completeInPlace(task: MineTaskItem): Promise<void> {
    try {
      await apiRequest(`/api/v1/projects/${task.project_uid}/tasks/${task.task_uid}/status`, {
        method: "POST",
        csrf: true,
        body: { status: "done" },
      });
      await loadMine();
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function changeDefaultHome(home: "projects" | "mine"): Promise<void> {
    await onSetDefaultHome(home);
    await loadMine();
  }

  const currentList = $derived.by((): MineTaskItem[] => {
    if (!data) return [];
    switch (activeTab) {
      case "today":
        return data.today;
      case "overdue":
        return data.overdue;
      case "due_soon":
        return data.due_soon;
      case "assigned":
        return data.assigned_to_me;
      case "subtasks":
        return data.my_subtasks;
      case "created":
        return data.created_by_me;
      case "done":
        return data.completed_by_me;
    }
  });

  onMount(() => {
    void loadMine();
  });
</script>

<div class="nk-mine-root" data-testid="mine-workspace">
  {#if loading && !data}
    <p class="nk-muted">{t("system.status.loading")}</p>
  {:else if errMsg}
    <div class="nk-error" role="alert">
      {errMsg}
      <button type="button" class="nk-button" onclick={() => void loadMine()}>
        {t("ui.state.retry")}
      </button>
    </div>
  {:else if data}
    <div class="nk-row" style="gap: 0.5rem; flex-wrap: wrap; margin-bottom: 1rem;">
      <span class="nk-muted">{t("app.tools.default_home")}:</span>
      <button
        type="button"
        class="nk-button"
        aria-pressed={data.default_home === "projects"}
        data-testid="mine-home-projects"
        onclick={() => void changeDefaultHome("projects")}
      >
        {t("app.tools.default_home_projects")}
      </button>
      <button
        type="button"
        class="nk-button"
        aria-pressed={data.default_home === "mine"}
        data-testid="mine-home-mine"
        onclick={() => void changeDefaultHome("mine")}
      >
        {t("app.tools.default_home_mine")}
      </button>
    </div>

    <div class="nk-row" style="gap: 0.5rem; flex-wrap: wrap; margin-bottom: 1rem;" role="tablist">
      <button type="button" role="tab" class="nk-button" aria-selected={activeTab === "today"} data-testid="mine-tab-today" onclick={() => (activeTab = "today")}>
        {t("mine.tab.today")} ({data.counts.today})
      </button>
      <button type="button" role="tab" class="nk-button" aria-selected={activeTab === "overdue"} data-testid="mine-tab-overdue" onclick={() => (activeTab = "overdue")}>
        {t("progress.metric.overdue")} ({data.counts.overdue})
      </button>
      <button type="button" role="tab" class="nk-button" aria-selected={activeTab === "due_soon"} data-testid="mine-tab-due-soon" onclick={() => (activeTab = "due_soon")}>
        {t("progress.metric.due_soon")} ({data.counts.due_soon})
      </button>
      <button type="button" role="tab" class="nk-button" aria-selected={activeTab === "assigned"} data-testid="mine-tab-assigned" onclick={() => (activeTab = "assigned")}>
        {t("mine.tab.assigned")} ({data.counts.assigned_to_me})
      </button>
      <button type="button" role="tab" class="nk-button" aria-selected={activeTab === "subtasks"} data-testid="mine-tab-subtasks" onclick={() => (activeTab = "subtasks")}>
        {t("mine.tab.subtasks")} ({data.counts.my_subtasks})
      </button>
      <button type="button" role="tab" class="nk-button" aria-selected={activeTab === "created"} data-testid="mine-tab-created" onclick={() => (activeTab = "created")}>
        {t("mine.tab.created")} ({data.counts.created_by_me})
      </button>
      <button type="button" role="tab" class="nk-button" aria-selected={activeTab === "done"} data-testid="mine-tab-done" onclick={() => (activeTab = "done")}>
        {t("mine.tab.done")} ({data.counts.completed_by_me})
      </button>
    </div>

    <div class="nk-card" style="margin-bottom: 1rem;" data-testid="mine-task-list">
      {#if currentList.length === 0}
        <p class="nk-muted">{t("app.page.mine_empty")}</p>
      {:else}
        <ul style="list-style: none; padding: 0; margin: 0; display: grid; gap: 0.5rem;">
          {#each currentList as item (item.task_uid)}
            <li
              class="nk-row"
              style="justify-content: space-between; align-items: center; padding: 0.5rem; border: 1px solid var(--nk-border, #d1d5db); border-radius: 6px;"
              data-testid={`mine-task-${item.task_uid}`}
            >
              <div>
                <strong>{item.title}</strong>
                {#if item.parent_title}
                  <span class="nk-muted"> ({item.parent_title})</span>
                {/if}
                <div class="nk-muted" style="font-size: 0.85rem;">
                  {item.project_name}{item.due_date ? ` · ${item.due_date}` : ""}
                </div>
              </div>
              <div class="nk-row" style="gap: 0.5rem;">
                {#if item.status !== "done"}
                  <button
                    type="button"
                    class="nk-button"
                    data-testid={`mine-complete-${item.task_uid}`}
                    onclick={() => void completeInPlace(item)}
                  >
                    {t("task.status.done")}
                  </button>
                {/if}
                <button
                  type="button"
                  class="nk-button"
                  onclick={() => onNavigate(`/projects/${item.project_uid}/tasks`)}
                >
                  {t("project.tab.tasks")}
                </button>
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </div>

    <div style="display: grid; grid-template-columns: repeat(auto-fit, minmax(16rem, 1fr)); gap: 1rem;">
      <section class="nk-card" data-testid="mine-favorites">
        <h2>{t("mine.tab.favorites")} ({data.counts.favorites_accessible + data.counts.favorites_invalid})</h2>
        {#if data.favorites.length === 0}
          <p class="nk-muted">{t("app.page.mine_empty")}</p>
        {:else}
          <ul style="list-style: none; padding: 0; margin: 0; display: grid; gap: 0.5rem;">
            {#each data.favorites as fav (fav.project_uid)}
              <li data-testid={`mine-fav-${fav.project_uid}`}>
                {#if fav.accessible}
                  <button
                    type="button"
                    class="nk-button"
                    onclick={() => onNavigate(`/projects/${fav.project_uid}`)}
                  >
                    {fav.project_name}
                  </button>
                {:else}
                  <button
                    type="button"
                    class="nk-button"
                    disabled
                    aria-disabled="true"
                    data-testid={`mine-fav-invalid-${fav.project_uid}`}
                  >
                    {t("mine.fav.invalid")}
                  </button>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      <section class="nk-card" data-testid="mine-recent">
        <h2>{t("mine.tab.recent")} ({data.counts.recent_visits})</h2>
        {#if data.recent_visits.length === 0}
          <p class="nk-muted">{t("app.page.mine_empty")}</p>
        {:else}
          <ul style="list-style: none; padding: 0; margin: 0; display: grid; gap: 0.5rem;">
            {#each data.recent_visits as rec (rec.project_uid)}
              <li>
                <button
                  type="button"
                  class="nk-button"
                  onclick={() => onNavigate(`/projects/${rec.project_uid}`)}
                >
                  {rec.project_name}
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      <section class="nk-card" data-testid="mine-mentions">
        <h2>{t("notif.kind.mention")} ({data.counts.mentions})</h2>
        {#if data.mentions.length === 0}
          <p class="nk-muted">{t("app.page.mine_empty")}</p>
        {:else}
          <ul style="list-style: none; padding: 0; margin: 0; display: grid; gap: 0.5rem;">
            {#each data.mentions as m (m.comment_uid)}
              <li>
                <strong>{m.author_name}</strong> ({m.project_name}): {m.body_excerpt}
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      <section class="nk-card" data-testid="mine-ai-sessions">
        <h2>{t("ai.mine.title")} ({aiSessions.length})</h2>
        {#if aiSessions.length === 0}
          <p class="nk-muted">{t("ai.mine.empty")}</p>
        {:else}
          <ul style="list-style: none; padding: 0; margin: 0; display: grid; gap: 0.5rem;">
            {#each aiSessions as s (s.session_uid)}
              <li
                class="nk-row"
                style="justify-content: space-between; align-items: center; gap: 0.5rem;"
                data-testid={`mine-ai-session-${s.session_uid}`}
              >
                <div>
                  <strong>{s.title.trim() || t("ai.sidebar.session_untitled")}</strong>
                  {#if s.draft_text.trim()}
                    <div class="nk-muted" style="font-size: 0.85rem;">{s.draft_text}</div>
                  {/if}
                </div>
                <button
                  type="button"
                  class="nk-button"
                  data-testid={`mine-ai-resume-${s.session_uid}`}
                  onclick={() => handleResumeAiSession(s.session_uid)}
                >
                  {t("ai.mine.resume")}
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      </section>
    </div>
  {/if}
</div>

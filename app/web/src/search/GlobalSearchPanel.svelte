<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  export interface SearchHit {
    item_key: string;
    resource_type: string;
    resource_uid: string;
    parent_uid: string;
    project_uid: string;
    title: string;
    snippet: string;
    content_version: number;
    location_anchor: string;
    author_uid: string;
    updated_at_ms: number;
    index_version: number;
    score: number;
  }

  interface SearchResponse {
    query: string;
    mode: string;
    embedding_enabled: boolean;
    index_version: number;
    total: number;
    hits: SearchHit[];
  }

  interface ProjectOption {
    project_uid: string;
    name: string;
  }

  let {
    t,
    query = "",
    typeFilter = "",
    projectFilter = "",
    updatedFilter = "",
    memberFilter = "",
    onUpdateFilters,
    onOpenHit,
    onClose,
  }: {
    t: Translator;
    query?: string;
    typeFilter?: string;
    projectFilter?: string;
    updatedFilter?: string;
    memberFilter?: string;
    onUpdateFilters: (next: {
      query: string;
      typeFilter: string;
      projectFilter: string;
      updatedFilter: string;
      memberFilter: string;
    }) => void;
    onOpenHit: (hit: SearchHit) => void;
    onClose: () => void;
  } = $props();

  let localQuery = $state("");
  let localType = $state("");
  let localProject = $state("");
  let localUpdated = $state("");
  let localMember = $state("");
  let projects = $state<ProjectOption[]>([]);
  let loading = $state(false);
  let errorMsg = $state<string | null>(null);
  let result = $state<SearchResponse | null>(null);
  let inputEl = $state<HTMLInputElement | null>(null);

  $effect(() => {
    localQuery = query;
    localType = typeFilter;
    localProject = projectFilter;
    localUpdated = updatedFilter;
    localMember = memberFilter;
  });

  function emitFilters(): void {
    onUpdateFilters({
      query: localQuery,
      typeFilter: localType,
      projectFilter: localProject,
      updatedFilter: localUpdated,
      memberFilter: localMember,
    });
  }

  function formatErr(e: unknown): string {
    if (e && typeof e === "object" && "message_id" in e) {
      const apiErr = e as ApiError;
      const translated = t(apiErr.message_id);
      if (translated && translated !== apiErr.message_id) {
        return translated;
      }
      if (apiErr.message) return apiErr.message;
    }
    return e instanceof Error ? e.message : String(e);
  }

  function handleSearchSubmit(e: SubmitEvent): void {
    e.preventDefault();
    void runSearch();
  }

  function computeUpdatedAfterMs(preset: string): number | null {
    const now = Date.now();
    if (preset === "24h") return now - 24 * 60 * 60 * 1000;
    if (preset === "7d") return now - 7 * 24 * 60 * 60 * 1000;
    if (preset === "30d") return now - 30 * 24 * 60 * 60 * 1000;
    return null;
  }

  async function runSearch(): Promise<void> {
    emitFilters();
    const trimmed = localQuery.trim();
    if (!trimmed) {
      result = null;
      errorMsg = null;
      return;
    }
    loading = true;
    errorMsg = null;
    try {
      const qs = new URLSearchParams();
      qs.set("q", trimmed);
      if (localProject) qs.set("project_uid", localProject);
      if (localType) qs.set("types", localType);
      const trimmedMember = localMember.trim();
      if (trimmedMember) qs.set("member_uid", trimmedMember);
      const afterMs = computeUpdatedAfterMs(localUpdated);
      if (afterMs !== null) qs.set("updated_after_ms", String(afterMs));
      qs.set("limit", "30");
      result = await apiRequest<SearchResponse>(`/api/v1/search?${qs.toString()}`);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      loading = false;
    }
  }

  async function loadProjects(): Promise<void> {
    try {
      const res = await apiRequest<{ projects?: ProjectOption[] }>("/api/v1/projects");
      projects = res.projects ?? [];
    } catch {
      projects = [];
    }
  }

  function typeLabelKey(rt: string): string {
    const allowed = ["project", "task", "comment", "doc", "table", "record", "workbook", "file"];
    return allowed.includes(rt) ? `search.type.${rt}` : "search.type.all";
  }

  onMount(() => {
    void loadProjects();
    inputEl?.focus();
    if (localQuery.trim()) {
      void runSearch();
    }
  });
</script>

<section class="nk-popover" aria-label={t("app.tools.search")} data-testid="panel-search" style="max-width: 680px; width: min(92vw, 680px);">
  <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
    <strong>{t("app.tools.search")}</strong>
    <button type="button" class="nk-button" data-testid="search-close-btn" onclick={onClose}>
      {t("app.tools.close")}
    </button>
  </div>

  <form
    class="nk-row"
    style="gap: 0.5rem; margin-bottom: 0.5rem;"
    onsubmit={handleSearchSubmit}
  >
    <input
      bind:this={inputEl}
      class="nk-input"
      style="flex: 1;"
      type="search"
      data-testid="search-query-input"
      aria-label={t("app.tools.search")}
      placeholder={t("app.tools.search_placeholder")}
      bind:value={localQuery}
      oninput={() => emitFilters()}
    />
    <button type="submit" class="nk-button nk-button-primary" data-testid="search-submit-btn" disabled={loading}>
      {t("search.action.submit")}
    </button>
  </form>

  <div class="nk-row" style="gap: 0.5rem; flex-wrap: wrap; margin-bottom: 0.6rem;">
    <label style="display: inline-flex; align-items: center; gap: 0.25rem; font-size: 0.85rem;">
      <span>{t("search.filter.type")}</span>
      <select
        class="nk-input"
        data-testid="search-filter-type"
        bind:value={localType}
        onchange={() => void runSearch()}
      >
        <option value="">{t("search.type.all")}</option>
        <option value="project">{t("search.type.project")}</option>
        <option value="task">{t("search.type.task")}</option>
        <option value="comment">{t("search.type.comment")}</option>
        <option value="doc">{t("search.type.doc")}</option>
        <option value="table">{t("search.type.table")}</option>
        <option value="record">{t("search.type.record")}</option>
        <option value="workbook">{t("search.type.workbook")}</option>
        <option value="file">{t("search.type.file")}</option>
      </select>
    </label>

    <label style="display: inline-flex; align-items: center; gap: 0.25rem; font-size: 0.85rem;">
      <span>{t("search.filter.project")}</span>
      <select
        class="nk-input"
        data-testid="search-filter-project"
        bind:value={localProject}
        onchange={() => void runSearch()}
      >
        <option value="">{t("search.filter.all_projects")}</option>
        {#each projects as p (p.project_uid)}
          <option value={p.project_uid}>{p.name}</option>
        {/each}
      </select>
    </label>

    <label style="display: inline-flex; align-items: center; gap: 0.25rem; font-size: 0.85rem;">
      <span>{t("search.filter.updated")}</span>
      <select
        class="nk-input"
        data-testid="search-filter-updated"
        bind:value={localUpdated}
        onchange={() => void runSearch()}
      >
        <option value="">{t("search.updated.any")}</option>
        <option value="24h">{t("search.updated.last_24h")}</option>
        <option value="7d">{t("search.updated.last_7d")}</option>
        <option value="30d">{t("search.updated.last_30d")}</option>
      </select>
    </label>

    <label style="display: inline-flex; align-items: center; gap: 0.25rem; font-size: 0.85rem;">
      <span>{t("search.filter.member")}</span>
      <input
        class="nk-input"
        style="width: 10rem;"
        type="text"
        data-testid="search-filter-member"
        placeholder={t("search.filter.member_placeholder")}
        bind:value={localMember}
        oninput={() => emitFilters()}
        onchange={() => void runSearch()}
      />
    </label>
  </div>

  {#if errorMsg}
    <p class="nk-muted" role="alert" data-testid="search-error">{errorMsg}</p>
  {:else if loading}
    <p class="nk-muted" data-testid="search-loading">{t("search.state.loading")}</p>
  {:else if result}
    <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.4rem; font-size: 0.85rem;">
      <span data-testid="search-result-count">{t("search.result.count", { total: result.total })}</span>
      <span class="nk-muted" data-testid="search-index-version">{t("search.result.index_version", { version: result.index_version })}</span>
    </div>
    {#if result.hits.length === 0}
      <p class="nk-muted" data-testid="search-empty">{t("search.state.empty")}</p>
    {:else}
      <ul style="list-style: none; padding: 0; margin: 0; max-height: 360px; overflow-y: auto; display: flex; flex-direction: column; gap: 0.4rem;" data-testid="search-hit-list">
        {#each result.hits as hit (hit.item_key)}
          <li style="border: 1px solid var(--nk-border, #d1d5db); border-radius: 6px; padding: 0.5rem;">
            <button
              type="button"
              class="nk-button"
              style="width: 100%; text-align: left; display: flex; flex-direction: column; gap: 0.2rem; background: transparent; border: none; padding: 0;"
              data-testid={`search-hit-${hit.resource_type}`}
              onclick={() => onOpenHit(hit)}
            >
              <span style="display: flex; justify-content: space-between; gap: 0.5rem; width: 100%;">
                <strong>{hit.title || hit.resource_uid}</strong>
                <span class="nk-muted" style="font-size: 0.8rem;">{t(typeLabelKey(hit.resource_type))}</span>
              </span>
              {#if hit.snippet}
                <span class="nk-muted" style="font-size: 0.85rem;">{hit.snippet}</span>
              {/if}
              <span class="nk-muted" style="font-size: 0.75rem;">{hit.location_anchor}</span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  {:else}
    <p class="nk-muted" data-testid="search-hint">{t("search.state.hint")}</p>
  {/if}
</section>

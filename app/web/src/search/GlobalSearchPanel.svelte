<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";
  import Icon, { type IconName } from "../ui/Icon.svelte";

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

  function typeIconName(rt: string): IconName {
    switch (rt) {
      case "project":
        return "projects";
      case "task":
        return "check-square";
      case "doc":
        return "doc";
      case "table":
      case "record":
        return "table";
      case "workbook":
        return "workbook";
      case "file":
        return "file";
      case "comment":
        return "info";
      default:
        return "search";
    }
  }

  onMount(() => {
    void loadProjects();
    inputEl?.focus();
    if (localQuery.trim()) {
      void runSearch();
    }
  });
</script>

<section class="nk-popover nk-search-panel liquid-glass-menu nk-materialize" aria-label={t("app.tools.search")} data-testid="panel-search">
  <div class="nk-search-head">
    <div class="nk-search-title-wrap">
      <Icon name="search" size={16} />
      <strong class="nk-search-title">{t("app.tools.search")}</strong>
      <kbd class="nk-kbd liquid-glass-chip" aria-hidden="true">⌘K</kbd>
    </div>
    <button
      type="button"
      class="nk-panel-close-btn"
      data-testid="search-close-btn"
      aria-label={t("app.tools.close")}
      title={t("app.tools.close")}
      onclick={onClose}
    >
      <Icon name="close" size={16} />
    </button>
  </div>

  <form class="nk-search-form" onsubmit={handleSearchSubmit}>
    <div class="nk-search-input-wrap">
      <span class="nk-search-input-icon" aria-hidden="true">
        <Icon name="search" size={16} />
      </span>
      <input
        bind:this={inputEl}
        class="nk-input nk-search-input"
        type="search"
        data-testid="search-query-input"
        aria-label={t("app.tools.search")}
        placeholder={t("app.tools.search_placeholder")}
        bind:value={localQuery}
        oninput={() => emitFilters()}
      />
    </div>
    <button
      type="submit"
      class="nk-button nk-button-primary liquid-glass-primary nk-search-submit"
      data-testid="search-submit-btn"
      disabled={loading}
    >
      {t("search.action.submit")}
    </button>
  </form>

  <div class="nk-search-filters">
    <label class="nk-search-filter">
      <span>{t("search.filter.type")}</span>
      <select
        class="nk-input nk-search-select"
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

    <label class="nk-search-filter">
      <span>{t("search.filter.project")}</span>
      <select
        class="nk-input nk-search-select"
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

    <label class="nk-search-filter">
      <span>{t("search.filter.updated")}</span>
      <select
        class="nk-input nk-search-select"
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

    <label class="nk-search-filter">
      <span>{t("search.filter.member")}</span>
      <input
        class="nk-input nk-search-member"
        type="text"
        data-testid="search-filter-member"
        placeholder={t("search.filter.member_placeholder")}
        bind:value={localMember}
        oninput={() => emitFilters()}
        onchange={() => void runSearch()}
      />
    </label>
  </div>

  <div class="nk-search-results">
    {#if errorMsg}
      <p class="nk-alert-error nk-search-status" role="alert" data-testid="search-error">
        <Icon name="alert" size={16} />
        <span>{errorMsg}</span>
      </p>
    {:else if loading}
      <div class="nk-search-loading" data-testid="search-loading">
        <span class="nk-pulse-dot" aria-hidden="true"></span>
        <span class="nk-muted">{t("search.state.loading")}</span>
      </div>
    {:else if result}
      <div class="nk-search-meta">
        <span data-testid="search-result-count">{t("search.result.count", { total: result.total })}</span>
        <span class="nk-muted" data-testid="search-index-version">{t("search.result.index_version", { version: result.index_version })}</span>
      </div>
      {#if result.hits.length === 0}
        <p class="nk-muted nk-search-empty" data-testid="search-empty">{t("search.state.empty")}</p>
      {:else}
        <ul class="nk-search-hit-list" data-testid="search-hit-list">
          {#each result.hits as hit (hit.item_key)}
            <li class="nk-search-hit-item">
              <button
                type="button"
                class="nk-search-hit-btn"
                data-testid={`search-hit-${hit.resource_type}`}
                onclick={() => onOpenHit(hit)}
              >
                <span class="nk-search-hit-icon" aria-hidden="true">
                  <Icon name={typeIconName(hit.resource_type)} size={16} />
                </span>
                <span class="nk-search-hit-body">
                  <span class="nk-search-hit-top">
                    <strong class="nk-search-hit-title">{hit.title || hit.resource_uid}</strong>
                    <span class="liquid-glass-chip nk-search-type-chip">{t(typeLabelKey(hit.resource_type))}</span>
                  </span>
                  {#if hit.snippet}
                    <span class="nk-muted nk-search-hit-snippet">{hit.snippet}</span>
                  {/if}
                  <span class="nk-muted nk-search-hit-anchor">{hit.location_anchor}</span>
                </span>
              </button>
            </li>
          {/each}
        </ul>
      {/if}
    {:else}
      <p class="nk-muted nk-search-empty" data-testid="search-hint">{t("search.state.hint")}</p>
    {/if}
  </div>
</section>

<style>
  .nk-search-panel {
    width: 100%;
    max-width: 42.5rem;
    padding: 1rem 1.1rem;
    border-radius: 1.25rem;
    margin-bottom: 0;
  }

  .nk-search-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    margin-bottom: 0.7rem;
  }

  .nk-search-title-wrap {
    display: inline-flex;
    align-items: center;
    gap: 0.45rem;
    color: var(--nk-text);
  }

  .nk-search-title {
    font-size: 0.96rem;
    letter-spacing: -0.01em;
  }

  .nk-kbd {
    font-family: var(--nk-font-mono);
    font-size: 0.7rem;
    font-weight: 600;
    padding: 0.14rem 0.42rem;
    border-radius: 0.45rem;
    color: var(--nk-text-muted);
    line-height: 1.2;
  }

  .nk-panel-close-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 1.9rem;
    height: 1.9rem;
    border: none;
    border-radius: 9999px;
    background: transparent;
    color: var(--nk-text-muted);
    cursor: pointer;
    transition: background 150ms ease, color 150ms ease, transform 100ms ease-out;
  }

  .nk-panel-close-btn:hover {
    background: var(--nk-surface-hover);
    color: var(--nk-text);
  }

  .nk-panel-close-btn:active {
    transform: scale(0.94);
  }

  .nk-search-form {
    display: flex;
    gap: 0.5rem;
    margin-bottom: 0.7rem;
  }

  .nk-search-input-wrap {
    position: relative;
    flex: 1;
    min-width: 0;
  }

  .nk-search-input-icon {
    position: absolute;
    left: 0.75rem;
    top: 50%;
    transform: translateY(-50%);
    color: var(--nk-text-muted);
    display: inline-flex;
    pointer-events: none;
  }

  .nk-search-input {
    padding-left: 2.25rem;
  }

  .nk-search-submit {
    flex-shrink: 0;
    white-space: nowrap;
  }

  .nk-search-filters {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 0.45rem;
    padding-bottom: 0.75rem;
    border-bottom: 1px solid var(--nk-divider);
  }

  .nk-search-filter {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
    font-size: 0.76rem;
    font-weight: 500;
    color: var(--nk-text-muted);
    min-width: 0;
  }

  .nk-search-select,
  .nk-search-member {
    font-size: 0.82rem;
    padding: 0.36rem 0.55rem;
  }

  .nk-search-results {
    padding-top: 0.65rem;
  }

  .nk-search-status {
    display: flex;
    align-items: center;
    gap: 0.45rem;
    margin: 0;
    font-size: 0.86rem;
  }

  .nk-search-loading {
    display: flex;
    align-items: center;
    gap: 0.55rem;
    padding: 0.9rem 0.25rem;
  }

  .nk-search-meta {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    margin-bottom: 0.4rem;
    font-size: 0.8rem;
    color: var(--nk-text-muted);
    font-variant-numeric: tabular-nums;
  }

  .nk-search-empty {
    margin: 0;
    padding: 0.9rem 0.25rem;
    font-size: 0.88rem;
  }

  .nk-search-hit-list {
    list-style: none;
    padding: 0;
    margin: 0;
    max-height: 22rem;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
  }

  .nk-search-hit-item + .nk-search-hit-item {
    border-top: 1px solid var(--nk-divider);
  }

  .nk-search-hit-btn {
    width: 100%;
    text-align: left;
    display: flex;
    align-items: flex-start;
    gap: 0.7rem;
    padding: 0.65rem 0.5rem;
    border: none;
    border-radius: 0.75rem;
    background: transparent;
    color: var(--nk-text);
    font: inherit;
    cursor: pointer;
    transition: background 150ms ease, transform 100ms ease-out;
  }

  .nk-search-hit-btn:hover {
    background: var(--nk-surface-hover);
  }

  .nk-search-hit-btn:active {
    transform: scale(0.99);
  }

  .nk-search-hit-icon {
    width: 2rem;
    height: 2rem;
    border-radius: 0.65rem;
    background: var(--nk-surface-subtle);
    color: var(--nk-accent);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    margin-top: 0.1rem;
  }

  .nk-search-hit-body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
  }

  .nk-search-hit-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
  }

  .nk-search-hit-title {
    font-size: 0.92rem;
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-search-type-chip {
    font-size: 0.72rem;
    font-weight: 600;
    padding: 0.12rem 0.48rem;
    border-radius: 9999px;
    color: var(--nk-text-muted);
    flex-shrink: 0;
  }

  .nk-search-hit-snippet {
    font-size: 0.82rem;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }

  .nk-search-hit-anchor {
    font-family: var(--nk-font-mono);
    font-size: 0.72rem;
    opacity: 0.85;
  }

  @media (max-width: 640px) {
    .nk-search-filters {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }
</style>

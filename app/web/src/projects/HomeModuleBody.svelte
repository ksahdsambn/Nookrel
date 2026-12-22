<script lang="ts">
  import { onMount, type Component } from "svelte";
  import { apiRequest } from "../api/client";
  import Icon from "../ui/Icon.svelte";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  export interface QuickLinkItem {
    label: string;
    url: string;
  }

  export interface HomeModuleData {
    module_id: string;
    kind: "overview" | "tasks" | "docs" | "tables" | "files" | "progress_activity" | "ai_summary";
    config_label: string;
    width: "half" | "full";
    pinned_table_uid?: string | undefined;
    pinned_view_uid?: string | undefined;
    quick_links?: QuickLinkItem[] | undefined;
  }

  interface TaskLite {
    task_uid: string;
    title: string;
    status: string;
  }

  interface DocLite {
    doc_uid: string;
    title: string;
  }

  interface TableLite {
    table_uid: string;
    name: string;
    primary_field_uid?: string;
    fields?: Array<{ field_uid: string; name: string; is_primary?: boolean }>;
  }

  interface ViewLite {
    view_uid: string;
    name: string;
    view_type: string;
  }

  interface RecordLite {
    record_uid: string;
    values: Record<string, unknown>;
  }

  interface WorkbookLite {
    workbook_uid: string;
    name: string;
  }

  interface FileLite {
    file_uid: string;
    name: string;
  }

  interface ActivityLite {
    action: string;
    summary: string;
  }

  let {
    t,
    projectUid,
    projectDescription = "",
    canWrite = false,
    canEditLayout = false,
    mod,
    onUpdateModule,
    onNavigate,
  }: {
    t: Translator;
    projectUid: string;
    projectDescription?: string;
    canWrite?: boolean;
    canEditLayout?: boolean;
    mod: HomeModuleData;
    onUpdateModule: (updated: HomeModuleData) => void;
    onNavigate: (path: string) => void;
  } = $props();

  let tasks = $state<TaskLite[]>([]);
  let docs = $state<DocLite[]>([]);
  let tables = $state<TableLite[]>([]);
  let workbooks = $state<WorkbookLite[]>([]);
  let viewsForPinned = $state<ViewLite[]>([]);
  let pinnedRecords = $state<RecordLite[]>([]);
  let pinnedPrimaryFieldUid = $state<string>("");
  let files = $state<FileLite[]>([]);
  let activities = $state<ActivityLite[]>([]);
  let progressCompletionPct = $state<number | null>(null);

  let quickTaskTitle = $state("");
  let quickRecordText = $state("");
  let newLinkLabel = $state("");
  let newLinkUrl = $state("");
  let copiedLink = $state(false);
  let busy = $state(false);
  let localError = $state<string | null>(null);
  let AiHomeSummaryComp = $state<Component<any> | null>(null);

  $effect(() => {
    if (mod.kind === "ai_summary" && !AiHomeSummaryComp) {
      void import("../ai/AiHomeSummaryCard.svelte")
        .then((m) => {
          AiHomeSummaryComp = m.default;
        })
        .catch(() => {
          // Ignore aborted chunk preloads during route navigation.
        });
    }
  });

  async function loadModuleData(): Promise<void> {
    const puid = encodeURIComponent(projectUid);
    localError = null;
    try {
      if (mod.kind === "tasks") {
        const res = await apiRequest<{ tasks?: TaskLite[] }>(
          `/api/v1/projects/${puid}/tasks/workspace`,
        );
        tasks = (res.tasks ?? []).slice(0, 6);
      } else if (mod.kind === "docs") {
        const res = await apiRequest<{ documents?: DocLite[] }>(`/api/v1/projects/${puid}/docs`);
        docs = (res.documents ?? []).slice(0, 6);
      } else if (mod.kind === "tables") {
        const [tRes, wbRes] = await Promise.all([
          apiRequest<{ tables?: TableLite[] }>(`/api/v1/projects/${puid}/tables`),
          apiRequest<{ workbooks?: WorkbookLite[] }>(`/api/v1/projects/${puid}/workbooks`),
        ]);
        tables = tRes.tables ?? [];
        workbooks = wbRes.workbooks ?? [];
        if (mod.pinned_table_uid) {
          await loadPinnedTableDetails(mod.pinned_table_uid);
        }
      } else if (mod.kind === "files") {
        const res = await apiRequest<{ files?: FileLite[] }>(`/api/v1/projects/${puid}/files`);
        files = (res.files ?? []).slice(0, 6);
      } else if (mod.kind === "progress_activity") {
        const [pRes, aRes] = await Promise.all([
          apiRequest<{ metrics?: { completion_pct?: number }; completion_pct?: number }>(
            `/api/v1/projects/${puid}/progress`,
          ).catch(() => null),
          apiRequest<{ entries?: ActivityLite[] }>(`/api/v1/projects/${puid}/activity`).catch(
            () => null,
          ),
        ]);
        progressCompletionPct =
          pRes?.metrics?.completion_pct ?? pRes?.completion_pct ?? 0;
        activities = (aRes?.entries ?? []).slice(0, 5);
      }
    } catch {
      // keep module resilient
    }
  }

  async function loadPinnedTableDetails(tableUid: string): Promise<void> {
    const puid = encodeURIComponent(projectUid);
    const tuid = encodeURIComponent(tableUid);
    try {
      const [vRes, dRes, rRes] = await Promise.all([
        apiRequest<{ views?: ViewLite[] }>(`/api/v1/projects/${puid}/tables/${tuid}/views`).catch(
          () => ({ views: [] }),
        ),
        apiRequest<{ table?: TableLite }>(`/api/v1/projects/${puid}/tables/${tuid}`).catch(
          () => ({ table: undefined }),
        ),
        apiRequest<{ records?: RecordLite[] }>(
          `/api/v1/projects/${puid}/tables/${tuid}/records?limit=5`,
        ).catch(() => ({ records: [] })),
      ]);
      viewsForPinned = vRes.views ?? [];
      const tbl = dRes.table;
      pinnedPrimaryFieldUid =
        tbl?.primary_field_uid ||
        tbl?.fields?.find((f) => f.is_primary)?.field_uid ||
        tbl?.fields?.[0]?.field_uid ||
        "";
      pinnedRecords = (rRes.records ?? []).slice(0, 5);
    } catch {
      viewsForPinned = [];
      pinnedRecords = [];
    }
  }

  async function quickAddTask(e: Event): Promise<void> {
    e.preventDefault();
    const title = quickTaskTitle.trim();
    if (!title || !canWrite) return;
    busy = true;
    localError = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/tasks`, {
        method: "POST",
        csrf: true,
        body: { title, description: "" },
      });
      quickTaskTitle = "";
      await loadModuleData();
    } catch (err) {
      localError = err instanceof Error ? err.message : String(err);
    } finally {
      busy = false;
    }
  }

  async function quickAddPinnedRecord(e: Event): Promise<void> {
    e.preventDefault();
    const val = quickRecordText.trim();
    if (!val || !canWrite || !mod.pinned_table_uid || !pinnedPrimaryFieldUid) return;
    busy = true;
    localError = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(mod.pinned_table_uid)}/records`,
        {
          method: "POST",
          csrf: true,
          body: { values: { [pinnedPrimaryFieldUid]: val } },
        },
      );
      quickRecordText = "";
      await loadPinnedTableDetails(mod.pinned_table_uid);
    } catch (err) {
      localError = err instanceof Error ? err.message : String(err);
    } finally {
      busy = false;
    }
  }

  function handlePinTableChange(nextTableUid: string): void {
    const updated: HomeModuleData = {
      ...mod,
      pinned_table_uid: nextTableUid || undefined,
      pinned_view_uid: undefined,
    };
    onUpdateModule(updated);
    if (nextTableUid) {
      void loadPinnedTableDetails(nextTableUid);
    } else {
      viewsForPinned = [];
      pinnedRecords = [];
    }
  }

  function handlePinViewChange(nextViewUid: string): void {
    onUpdateModule({
      ...mod,
      pinned_view_uid: nextViewUid || undefined,
    });
  }

  function safeQuickLinkUrl(raw: string): string {
    const trimmed = raw.trim();
    if (
      (trimmed.startsWith("/") && !trimmed.startsWith("//")) ||
      trimmed.startsWith("https://") ||
      trimmed.startsWith("http://")
    ) {
      return trimmed;
    }
    return "#";
  }

  function handleQuickLinkClick(e: MouseEvent, rawUrl: string): void {
    const safeUrl = safeQuickLinkUrl(rawUrl);
    if (safeUrl === "#") {
      e.preventDefault();
      return;
    }
    if (safeUrl.startsWith("/")) {
      e.preventDefault();
      onNavigate(safeUrl);
    }
  }

  function handleAddQuickLink(e: Event): void {
    e.preventDefault();
    const label = newLinkLabel.trim();
    const url = newLinkUrl.trim();
    if (!label || !url) return;
    const links = [...(mod.quick_links ?? []), { label, url }];
    onUpdateModule({ ...mod, quick_links: links });
    newLinkLabel = "";
    newLinkUrl = "";
  }

  function handleRemoveQuickLink(idx: number): void {
    const links = (mod.quick_links ?? []).filter((_, i) => i !== idx);
    onUpdateModule({ ...mod, quick_links: links });
  }

  async function copyInternalLink(): Promise<void> {
    const url = `${window.location.origin}/projects/${encodeURIComponent(projectUid)}`;
    try {
      await navigator.clipboard?.writeText(url);
    } catch {
      // clipboard may be restricted in headless browser
    }
    copiedLink = true;
    setTimeout(() => (copiedLink = false), 1500);
  }

  function pinnedTableName(): string {
    return tables.find((x) => x.table_uid === mod.pinned_table_uid)?.name ?? mod.pinned_table_uid ?? "";
  }

  function pinnedViewName(): string {
    return viewsForPinned.find((v) => v.view_uid === mod.pinned_view_uid)?.name ?? mod.pinned_view_uid ?? "";
  }

  onMount(() => {
    void loadModuleData();
  });

  $effect(() => {
    if (mod.kind === "tables" && mod.pinned_table_uid) {
      void loadPinnedTableDetails(mod.pinned_table_uid);
    }
  });
</script>

<div class="nk-mod-body" data-testid={`mod-body-${mod.module_id}`}>
  {#if localError}
    <p class="nk-alert-error" role="alert">{localError}</p>
  {/if}

  {#if mod.kind === "overview"}
    <p class="nk-mod-desc">{projectDescription || t("project.home.overview_empty_desc")}</p>
    <div class="nk-row" style="gap: 0.45rem; flex-wrap: wrap;">
      <button type="button" class="nk-button nk-mod-mini-btn" data-testid="copy-project-link" onclick={() => void copyInternalLink()}>
        <Icon name={copiedLink ? "check" : "copy"} size={13} />
        <span>{copiedLink ? t("project.home.link_copied") : t("project.home.copy_internal_link")}</span>
      </button>
    </div>
    {#if (mod.quick_links ?? []).length > 0}
      <ul class="nk-mod-pills" data-testid="home-quick-links">
        {#each mod.quick_links ?? [] as link, idx (`${idx}:${link.url}`)}
          {@const safeHref = safeQuickLinkUrl(link.url)}
          <li class="nk-mod-pill-item">
            <a
              href={safeHref}
              class="liquid-glass-chip nk-mod-quick-link"
              rel={safeHref.startsWith("http") ? "noopener noreferrer" : undefined}
              onclick={(e) => handleQuickLinkClick(e, link.url)}
            >
              <Icon name="external" size={12} />
              <span>{link.label}</span>
            </a>
            {#if canEditLayout}
              <button
                type="button"
                class="nk-mod-pill-rm"
                aria-label={t("project.home.remove_module")}
                onclick={() => handleRemoveQuickLink(idx)}
              >
                ×
              </button>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
    {#if canEditLayout}
      <form class="nk-mod-inline-form" onsubmit={handleAddQuickLink}>
        <input class="nk-input nk-mod-flex-input" type="text" placeholder={t("project.home.quick_link_label")} data-testid="quick-link-label" bind:value={newLinkLabel} />
        <input class="nk-input nk-mod-flex-input" type="text" placeholder={t("project.home.quick_link_url")} data-testid="quick-link-url" bind:value={newLinkUrl} />
        <button type="submit" class="nk-button nk-mod-mini-btn" data-testid="add-quick-link-btn">
          <Icon name="plus" size={13} />
          <span>{t("project.home.add_quick_link")}</span>
        </button>
      </form>
    {/if}

  {:else if mod.kind === "tasks"}
    {#if canWrite}
      <form class="nk-mod-inline-form" onsubmit={quickAddTask}>
        <input class="nk-input nk-mod-flex-input" type="text" placeholder={t("project.home.quick_task_placeholder")} data-testid="home-quick-task-input" bind:value={quickTaskTitle} />
        <button type="submit" class="nk-button nk-mod-mini-btn" disabled={busy} data-testid="home-quick-task-btn">
          <Icon name="plus" size={13} />
          <span>{t("project.home.quick_add")}</span>
        </button>
      </form>
    {/if}
    {#if tasks.length === 0}
      <div class="nk-mod-empty">
        <Icon name="check-square" size={18} />
        <p class="nk-muted" style="margin: 0;">{t("project.home.empty_tasks")}</p>
      </div>
    {:else}
      <ul class="nk-mod-list">
        {#each tasks as tk (tk.task_uid)}
          <li>
            <button
              type="button"
              class="nk-mod-row-btn"
              onclick={() => onNavigate(`/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(tk.task_uid)}`)}
            >
              <Icon name="check-square" size={14} />
              <span class="nk-mod-row-text">{tk.title}</span>
              <Icon name="chevron-right" size={13} class="nk-mod-row-arrow" />
            </button>
          </li>
        {/each}
      </ul>
    {/if}

  {:else if mod.kind === "docs"}
    {#if docs.length === 0}
      <div class="nk-mod-empty">
        <Icon name="doc" size={18} />
        <p class="nk-muted" style="margin: 0;">{t("project.home.empty_docs")}</p>
      </div>
    {:else}
      <ul class="nk-mod-list">
        {#each docs as d (d.doc_uid)}
          <li>
            <button
              type="button"
              class="nk-mod-row-btn"
              onclick={() => onNavigate(`/projects/${encodeURIComponent(projectUid)}/docs/${encodeURIComponent(d.doc_uid)}`)}
            >
              <Icon name="doc" size={14} />
              <span class="nk-mod-row-text">{d.title}</span>
              <Icon name="chevron-right" size={13} class="nk-mod-row-arrow" />
            </button>
          </li>
        {/each}
      </ul>
    {/if}
    <div>
      <button type="button" class="nk-button nk-mod-mini-btn" onclick={() => onNavigate(`/projects/${encodeURIComponent(projectUid)}/docs`)}>
        <span>{t("project.home.open_docs")}</span>
        <Icon name="chevron-right" size={13} />
      </button>
    </div>

  {:else if mod.kind === "tables"}
    {#if canEditLayout}
      <div class="nk-mod-inline-form">
        <select
          class="nk-input nk-mod-flex-input"
          aria-label={t("project.home.pin_table")}
          data-testid={`pin-table-${mod.module_id}`}
          value={mod.pinned_table_uid ?? ""}
          onchange={(e) => handlePinTableChange((e.currentTarget as HTMLSelectElement).value)}
        >
          <option value="">{t("project.home.pin_table_none")}</option>
          {#each tables as tb (tb.table_uid)}
            <option value={tb.table_uid}>{tb.name}</option>
          {/each}
        </select>
        {#if mod.pinned_table_uid}
          <select
            class="nk-input nk-mod-flex-input"
            aria-label={t("project.home.pin_view")}
            data-testid={`pin-view-${mod.module_id}`}
            value={mod.pinned_view_uid ?? ""}
            onchange={(e) => handlePinViewChange((e.currentTarget as HTMLSelectElement).value)}
          >
            <option value="">{t("project.home.pin_view_default")}</option>
            {#each viewsForPinned as vw (vw.view_uid)}
              <option value={vw.view_uid}>{vw.name}</option>
            {/each}
          </select>
        {/if}
      </div>
    {/if}

    {#if mod.pinned_table_uid}
      <div class="nk-mod-pinned" data-testid={`pinned-view-card-${mod.module_id}`}>
        <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.45rem;">
          <strong class="nk-mod-pinned-title" data-testid={`pinned-label-${mod.module_id}`}>
            <Icon name="table" size={14} />
            <span>{pinnedTableName()}{mod.pinned_view_uid ? ` · ${pinnedViewName()}` : ""}</span>
          </strong>
          <button type="button" class="nk-button nk-mod-mini-btn" onclick={() => onNavigate(`/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(mod.pinned_table_uid!)}`)}>
            <span>{t("project.home.open_table")}</span>
            <Icon name="external" size={12} />
          </button>
        </div>
        {#if canWrite && pinnedPrimaryFieldUid}
          <form class="nk-mod-inline-form" style="margin-bottom: 0.45rem;" onsubmit={quickAddPinnedRecord}>
            <input class="nk-input nk-mod-flex-input" type="text" placeholder={t("project.home.quick_record_placeholder")} data-testid={`pinned-add-input-${mod.module_id}`} bind:value={quickRecordText} />
            <button type="submit" class="nk-button nk-mod-mini-btn" disabled={busy} data-testid={`pinned-add-btn-${mod.module_id}`}>
              <Icon name="plus" size={13} />
              <span>{t("project.home.quick_add")}</span>
            </button>
          </form>
        {/if}
        {#if pinnedRecords.length === 0}
          <p class="nk-muted" style="margin: 0;">{t("project.home.empty_records")}</p>
        {:else}
          <ul class="nk-mod-list" data-testid={`pinned-records-${mod.module_id}`}>
            {#each pinnedRecords as rec (rec.record_uid)}
              <li>
                <button
                  type="button"
                  class="nk-mod-row-btn"
                  onclick={() => onNavigate(`/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(mod.pinned_table_uid!)}?record=${encodeURIComponent(rec.record_uid)}`)}
                >
                  <span class="nk-mod-row-text">{String(rec.values[pinnedPrimaryFieldUid] ?? rec.record_uid)}</span>
                  <Icon name="chevron-right" size={13} class="nk-mod-row-arrow" />
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      </div>
    {:else}
      <p class="nk-muted" style="margin: 0;">
        {t("project.home.tables_summary", { tables: tables.length, workbooks: workbooks.length })}
      </p>
      <div class="nk-row" style="gap: 0.4rem; flex-wrap: wrap;">
        <button type="button" class="nk-button nk-mod-mini-btn" onclick={() => onNavigate(`/projects/${encodeURIComponent(projectUid)}/tables`)}>
          <Icon name="table" size={13} />
          <span>{t("project.home.open_tables")}</span>
        </button>
      </div>
    {/if}

  {:else if mod.kind === "files"}
    {#if files.length === 0}
      <div class="nk-mod-empty">
        <Icon name="file" size={18} />
        <p class="nk-muted" style="margin: 0;">{t("project.home.empty_files")}</p>
      </div>
    {:else}
      <ul class="nk-mod-list">
        {#each files as f (f.file_uid)}
          <li class="nk-mod-static-row">
            <Icon name="file" size={14} />
            <span class="nk-mod-row-text">{f.name}</span>
          </li>
        {/each}
      </ul>
    {/if}
    <div>
      <button type="button" class="nk-button nk-mod-mini-btn" onclick={() => onNavigate(`/projects/${encodeURIComponent(projectUid)}/files`)}>
        <span>{t("project.home.open_files")}</span>
        <Icon name="chevron-right" size={13} />
      </button>
    </div>

  {:else if mod.kind === "progress_activity"}
    <div class="nk-mod-progress">
      <p class="nk-mod-progress-text" data-testid="home-progress-summary">
        {t("project.home.progress_pct", { pct: Math.round(progressCompletionPct ?? 0) })}
      </p>
      <div class="nk-progress-track" aria-hidden="true">
        <div
          class="nk-progress-fill"
          style={`width: ${Math.max(0, Math.min(100, Math.round(progressCompletionPct ?? 0)))}%;`}
        ></div>
      </div>
    </div>
    {#if activities.length === 0}
      <div class="nk-mod-empty">
        <Icon name="activity" size={18} />
        <p class="nk-muted" style="margin: 0;">{t("project.home.empty_activity")}</p>
      </div>
    {:else}
      <ul class="nk-mod-list">
        {#each activities as act, idx (`${idx}:${act.action}`)}
          <li class="nk-mod-static-row nk-muted">
            <Icon name="activity" size={13} />
            <span class="nk-mod-row-text">{act.summary || act.action}</span>
          </li>
        {/each}
      </ul>
    {/if}

  {:else if mod.kind === "ai_summary"}
    {#if AiHomeSummaryComp}
      <AiHomeSummaryComp {t} {projectUid} {canWrite} {onNavigate} />
    {:else}
      <p class="nk-muted" style="margin: 0;" data-testid="ai-home-summary-loading">
        {t("system.status.loading")}
      </p>
    {/if}
  {:else}
    <p class="nk-muted" style="margin: 0;">{t("project.home.ai_pending")}</p>
  {/if}
</div>

<style>
  .nk-mod-body {
    display: flex;
    flex-direction: column;
    gap: 0.6rem;
    min-width: 0;
  }

  .nk-mod-desc {
    margin: 0;
    font-size: 0.92rem;
    color: var(--nk-text);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .nk-mod-mini-btn {
    display: inline-flex;
    align-items: center;
    gap: 0.32rem;
    padding: 0.32rem 0.7rem;
    font-size: 0.82rem;
    border-radius: 0.65rem;
  }

  .nk-mod-pills {
    list-style: none;
    padding: 0;
    margin: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
  }

  .nk-mod-pill-item {
    display: inline-flex;
    align-items: center;
    gap: 0.2rem;
  }

  .nk-mod-quick-link {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    padding: 0.24rem 0.65rem;
    border-radius: 999px;
    font-size: 0.82rem;
    font-weight: 500;
    text-decoration: none;
    color: var(--nk-text);
  }

  .nk-mod-pill-rm {
    border: none;
    background: transparent;
    color: var(--nk-text-muted);
    cursor: pointer;
    font-size: 1rem;
    line-height: 1;
    padding: 0.1rem 0.25rem;
    border-radius: 999px;
  }

  .nk-mod-pill-rm:hover {
    color: var(--nk-danger);
    background: rgba(248, 113, 113, 0.14);
  }

  .nk-mod-inline-form {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.45rem;
  }

  .nk-mod-flex-input {
    flex: 1 1 8rem;
    min-width: 0;
  }

  .nk-mod-list {
    list-style: none;
    padding: 0;
    margin: 0;
    display: flex;
    flex-direction: column;
  }

  .nk-mod-list li + li {
    border-top: 1px solid rgba(148, 163, 184, 0.12);
  }

  .nk-mod-row-btn {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 0.5rem;
    padding: 0.48rem 0.4rem;
    background: transparent;
    border: none;
    border-radius: 0.55rem;
    color: var(--nk-text);
    font: inherit;
    font-size: 0.9rem;
    text-align: left;
    cursor: pointer;
    transition: background-color 140ms ease;
  }

  .nk-mod-row-btn:hover {
    background: rgba(148, 163, 184, 0.09);
  }

  .nk-mod-row-text {
    flex: 1 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-mod-row-btn :global(.nk-mod-row-arrow) {
    color: var(--nk-text-muted);
    flex-shrink: 0;
  }

  .nk-mod-static-row {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    padding: 0.42rem 0.4rem;
    font-size: 0.87rem;
  }

  .nk-mod-empty {
    display: flex;
    align-items: center;
    gap: 0.55rem;
    padding: 0.65rem 0.25rem;
    color: var(--nk-text-muted);
    font-size: 0.88rem;
  }

  .nk-mod-pinned {
    padding-top: 0.5rem;
    border-top: 1px solid rgba(148, 163, 184, 0.14);
  }

  .nk-mod-pinned-title {
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
    font-size: 0.9rem;
  }

  .nk-mod-progress {
    display: flex;
    flex-direction: column;
    gap: 0.4rem;
  }

  .nk-mod-progress-text {
    margin: 0;
    font-size: 0.92rem;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }

  .nk-mod-progress .nk-progress-track {
    height: 0.42rem;
  }
</style>

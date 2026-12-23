<script lang="ts">
  import { apiRequest, type ApiError } from "../api/client";
  import type { MessageParams } from "../i18n/index";
  import Icon from "../ui/Icon.svelte";

  type Translator = (id: string, params?: MessageParams) => string;

  export interface ResolvedDocTableRefData {
    kind?: "record" | "view";
    table_name?: string;
    record_uid?: string;
    view_uid?: string;
    view_name?: string;
    version?: number;
    schema_version?: number;
    field_labels?: Record<string, string>;
    values?: Record<string, unknown>;
    row_count?: number;
    rows?: Array<{
      record_uid: string;
      version: number;
      values: Record<string, unknown>;
    }>;
  }

  export interface ResolvedDocTableRef {
    ref_uid: string;
    doc_uid: string;
    block_uid: string;
    target_kind: "record" | "view";
    table_uid: string;
    target_uid: string;
    ref_mode: "live" | "snapshot";
    status: "ok" | "source_deleted" | "unauthorized";
    source_version: number;
    current_source_version: number | null;
    source_updated: boolean;
    captured_at_ms: number;
    data: ResolvedDocTableRefData | null;
    redacted_field_uids: string[];
  }

  interface TableSummaryOption {
    table_uid: string;
    name: string;
    primary_field_uid: string;
  }

  interface TableRecordOption {
    record_uid: string;
    version: number;
    values: Record<string, unknown>;
  }

  interface TableViewOption {
    view_uid: string;
    name: string;
    view_type?: string;
  }

  let {
    tf,
    projectUid,
    docUid,
    canWrite,
    defaultBlockUid = "",
    onRefsChanged,
  }: {
    tf: Translator;
    projectUid: string;
    docUid: string;
    canWrite: boolean;
    defaultBlockUid?: string;
    onRefsChanged?: (count?: number) => void;
  } = $props();

  let tableRefs = $state<ResolvedDocTableRef[]>([]);
  let loadingRefs = $state(false);
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);

  let tables = $state<TableSummaryOption[]>([]);
  let loadingTables = $state(false);
  let records = $state<TableRecordOption[]>([]);
  let views = $state<TableViewOption[]>([]);
  let loadingTargets = $state(false);

  let selectedTableUid = $state("");
  let selectedKind = $state<"record" | "view">("record");
  let selectedTargetUid = $state("");
  let selectedMode = $state<"live" | "snapshot">("live");

  let refsSeq = 0;
  let tablesSeq = 0;
  let targetsSeq = 0;

  function formatApiError(e: unknown): string {
    if (e && typeof e === "object" && "message_id" in e) {
      return tf((e as ApiError).message_id);
    }
    return tf("system.error.internal");
  }

  function formatPrimitiveOrObject(val: unknown): string {
    if (val === null || val === undefined) return "";
    if (Array.isArray(val)) {
      return val
        .map((item) => formatPrimitiveOrObject(item))
        .filter((s) => s.length > 0)
        .join(", ");
    }
    if (typeof val === "object") {
      const obj = val as Record<string, unknown>;
      if ("amount" in obj && "currency" in obj && obj.amount !== null && obj.amount !== undefined) {
        return `${String(obj.currency)} ${String(obj.amount)}`;
      }
      if ("label" in obj && obj.label !== null && obj.label !== undefined) {
        return String(obj.label);
      }
      if ("name" in obj && obj.name !== null && obj.name !== undefined) {
        return String(obj.name);
      }
      if ("value" in obj) {
        return formatPrimitiveOrObject(obj.value);
      }
      try {
        return JSON.stringify(val);
      } catch {
        return String(val);
      }
    }
    if (typeof val === "boolean") {
      return val ? "true" : "false";
    }
    return String(val);
  }

  function formatCellDisplay(val: unknown): string {
    if (val === null || val === undefined) return tf("docs.table_ref.empty_value");
    const formatted = formatPrimitiveOrObject(val);
    return formatted.length > 0 ? formatted : tf("docs.table_ref.empty_value");
  }

  function recordOptionLabel(rec: TableRecordOption): string {
    const tbl = tables.find((item) => item.table_uid === selectedTableUid);
    let primaryText = "";
    if (tbl && tbl.primary_field_uid && rec.values && tbl.primary_field_uid in rec.values) {
      primaryText = formatPrimitiveOrObject(rec.values[tbl.primary_field_uid]).trim();
    }
    if (!primaryText && rec.values) {
      for (const v of Object.values(rec.values)) {
        const candidate = formatPrimitiveOrObject(v).trim();
        if (candidate) {
          primaryText = candidate;
          break;
        }
      }
    }
    return primaryText ? `${primaryText} (${rec.record_uid})` : rec.record_uid;
  }

  function getRecordEntries(data: ResolvedDocTableRefData): Array<{ key: string; label: string; display: string }> {
    const values = data.values ?? {};
    const labels = data.field_labels ?? {};
    const seen = new Set<string>();
    const keys: string[] = [];
    for (const k of Object.keys(labels)) {
      seen.add(k);
      keys.push(k);
    }
    for (const k of Object.keys(values)) {
      if (!seen.has(k)) {
        seen.add(k);
        keys.push(k);
      }
    }
    const entries: Array<{ key: string; label: string; display: string }> = [];
    for (const k of keys) {
      const raw = values[k];
      if (raw === null || raw === undefined) continue;
      const display = formatPrimitiveOrObject(raw);
      if (display.length === 0) continue;
      entries.push({
        key: k,
        label: labels[k] ?? k,
        display,
      });
    }
    return entries;
  }

  function getViewColumns(data: ResolvedDocTableRefData): Array<{ key: string; label: string }> {
    const labels = data.field_labels ?? {};
    const seen = new Set<string>();
    const cols: Array<{ key: string; label: string }> = [];
    for (const [k, lbl] of Object.entries(labels)) {
      seen.add(k);
      cols.push({ key: k, label: lbl });
    }
    const rows = data.rows ?? [];
    for (const row of rows) {
      for (const k of Object.keys(row.values ?? {})) {
        if (!seen.has(k)) {
          seen.add(k);
          cols.push({ key: k, label: k });
        }
      }
    }
    return cols;
  }

  function getRefHeaderTitle(ref: ResolvedDocTableRef): string {
    if (ref.status === "unauthorized" || !ref.data) return "";
    const parts: string[] = [];
    if (ref.data.table_name) parts.push(ref.data.table_name);
    if (ref.target_kind === "view" && ref.data.view_name) {
      parts.push(ref.data.view_name);
    }
    return parts.join(" · ");
  }

  function syncDefaultTargetForKind(
    kind: "record" | "view",
    nextRecords: TableRecordOption[],
    nextViews: TableViewOption[],
  ): void {
    if (kind === "record") {
      if (nextRecords.some((r) => r.record_uid === selectedTargetUid)) return;
      selectedTargetUid = nextRecords[0]?.record_uid ?? "";
    } else {
      if (selectedTargetUid === "default" || nextViews.some((v) => v.view_uid === selectedTargetUid)) {
        return;
      }
      selectedTargetUid = "default";
    }
  }

  async function loadRefs(targetDocUid: string): Promise<void> {
    const seq = ++refsSeq;
    loadingRefs = true;
    errorMsg = null;
    try {
      const res = await apiRequest<{ table_refs: ResolvedDocTableRef[] }>(
        `/api/v1/docs/${encodeURIComponent(targetDocUid)}/table-refs`,
      );
      if (seq !== refsSeq) return;
      tableRefs = Array.isArray(res.table_refs) ? res.table_refs : [];
      onRefsChanged?.(tableRefs.length);
    } catch (e) {
      if (seq !== refsSeq) return;
      errorMsg = formatApiError(e);
    } finally {
      if (seq === refsSeq) {
        loadingRefs = false;
      }
    }
  }

  async function loadTableTargets(targetProjectUid: string, tableUid: string): Promise<void> {
    if (!tableUid) {
      records = [];
      views = [];
      selectedTargetUid = selectedKind === "view" ? "default" : "";
      return;
    }
    const seq = ++targetsSeq;
    loadingTargets = true;
    try {
      const [recRes, viewRes] = await Promise.all([
        apiRequest<{ records: TableRecordOption[] }>(
          `/api/v1/projects/${encodeURIComponent(targetProjectUid)}/tables/${encodeURIComponent(tableUid)}/records?limit=50`,
        ),
        apiRequest<{ views: TableViewOption[] }>(
          `/api/v1/projects/${encodeURIComponent(targetProjectUid)}/tables/${encodeURIComponent(tableUid)}/views`,
        ),
      ]);
      if (seq !== targetsSeq) return;
      records = Array.isArray(recRes.records) ? recRes.records : [];
      views = Array.isArray(viewRes.views) ? viewRes.views : [];
      syncDefaultTargetForKind(selectedKind, records, views);
    } catch (e) {
      if (seq !== targetsSeq) return;
      records = [];
      views = [];
      errorMsg = formatApiError(e);
    } finally {
      if (seq === targetsSeq) {
        loadingTargets = false;
      }
    }
  }

  async function loadTables(targetProjectUid: string): Promise<void> {
    const seq = ++tablesSeq;
    loadingTables = true;
    try {
      const res = await apiRequest<{ tables: TableSummaryOption[] }>(
        `/api/v1/projects/${encodeURIComponent(targetProjectUid)}/tables`,
      );
      if (seq !== tablesSeq) return;
      tables = Array.isArray(res.tables) ? res.tables : [];
      const nextTableUid =
        selectedTableUid && tables.some((tItem) => tItem.table_uid === selectedTableUid)
          ? selectedTableUid
          : (tables[0]?.table_uid ?? "");
      selectedTableUid = nextTableUid;
      if (nextTableUid) {
        await loadTableTargets(targetProjectUid, nextTableUid);
      } else {
        records = [];
        views = [];
        selectedTargetUid = "";
      }
    } catch (e) {
      if (seq !== tablesSeq) return;
      tables = [];
      errorMsg = formatApiError(e);
    } finally {
      if (seq === tablesSeq) {
        loadingTables = false;
      }
    }
  }

  function handleTableChange(): void {
    selectedTargetUid = selectedKind === "view" ? "default" : "";
    void loadTableTargets(projectUid, selectedTableUid);
  }

  function handleKindChange(): void {
    if (selectedKind === "record") {
      selectedTargetUid = records[0]?.record_uid ?? "";
    } else {
      selectedTargetUid = "default";
    }
  }

  function handleReloadClick(): void {
    void loadRefs(docUid);
  }

  async function handleInsertSubmit(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (!canWrite || busy || !selectedTableUid || !selectedTargetUid) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest<{ table_ref: ResolvedDocTableRef }>(
        `/api/v1/docs/${encodeURIComponent(docUid)}/table-refs`,
        {
          method: "POST",
          csrf: true,
          body: {
            ...(defaultBlockUid ? { block_uid: defaultBlockUid } : {}),
            target_kind: selectedKind,
            table_uid: selectedTableUid,
            target_uid: selectedTargetUid,
            ref_mode: selectedMode,
          },
        },
      );
      await loadRefs(docUid);
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  async function handleRefreshSnapshot(refUid: string): Promise<void> {
    if (!canWrite || busy) return;
    busy = true;
    errorMsg = null;
    try {
      const res = await apiRequest<{ table_ref: ResolvedDocTableRef }>(
        `/api/v1/docs/${encodeURIComponent(docUid)}/table-refs/${encodeURIComponent(refUid)}/refresh`,
        {
          method: "POST",
          csrf: true,
          body: {},
        },
      );
      tableRefs = tableRefs.map((item) => (item.ref_uid === refUid ? res.table_ref : item));
      onRefsChanged?.(tableRefs.length);
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  async function handleDeleteRef(refUid: string): Promise<void> {
    if (!canWrite || busy) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest<{ deleted_ref_uid: string }>(
        `/api/v1/docs/${encodeURIComponent(docUid)}/table-refs/${encodeURIComponent(refUid)}`,
        {
          method: "DELETE",
          csrf: true,
        },
      );
      tableRefs = tableRefs.filter((item) => item.ref_uid !== refUid);
      onRefsChanged?.(tableRefs.length);
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  $effect(() => {
    const currentDoc = docUid;
    const currentProj = projectUid;
    const writable = canWrite;
    void loadRefs(currentDoc);
    if (writable) {
      void loadTables(currentProj);
    }
  });
</script>

<section class="tref-panel" data-testid="doc-table-refs-panel">
  <div class="tref-panel-header">
    <h3 class="tref-panel-title">{tf("docs.table_ref.panel_title")}</h3>
    <button
      type="button"
      class="nk-btn-ghost tref-reload-btn"
      disabled={loadingRefs}
      onclick={handleReloadClick}
      data-testid="doc-tref-reload-btn"
    >
      <Icon name="refresh" size={14} />
      <span>{tf("docs.table_ref.reload_btn")}</span>
    </button>
  </div>

  {#if canWrite}
    <form class="tref-form" onsubmit={handleInsertSubmit} data-testid="doc-table-ref-form">
      {#if !loadingTables && tables.length === 0}
        <p class="nk-muted tref-empty-note">{tf("docs.table_ref.no_tables")}</p>
      {:else}
        <div class="tref-form-grid">
          <div class="tref-field">
            <label for="tref-table-select">{tf("docs.table_ref.table_label")}</label>
            <select
              id="tref-table-select"
              class="nk-input"
              bind:value={selectedTableUid}
              onchange={handleTableChange}
              disabled={loadingTables || busy}
              data-testid="doc-tref-table-select"
            >
              {#each tables as tbl (tbl.table_uid)}
                <option value={tbl.table_uid}>{tbl.name}</option>
              {/each}
            </select>
          </div>

          <div class="tref-field">
            <label for="tref-kind-select">{tf("docs.table_ref.kind_label")}</label>
            <select
              id="tref-kind-select"
              class="nk-input"
              bind:value={selectedKind}
              onchange={handleKindChange}
              disabled={busy}
              data-testid="doc-tref-kind-select"
            >
              <option value="record">{tf("docs.table_ref.kind_record")}</option>
              <option value="view">{tf("docs.table_ref.kind_view")}</option>
            </select>
          </div>

          <div class="tref-field tref-field--full">
            <label for="tref-target-select">{tf("docs.table_ref.target_label")}</label>
            <select
              id="tref-target-select"
              class="nk-input"
              bind:value={selectedTargetUid}
              disabled={loadingTargets || busy || (selectedKind === "record" && records.length === 0)}
              data-testid="doc-tref-target-select"
            >
              {#if selectedKind === "record"}
                {#if records.length === 0}
                  <option value="">{tf("docs.table_ref.target_empty")}</option>
                {:else}
                  {#each records as rec (rec.record_uid)}
                    <option value={rec.record_uid}>{recordOptionLabel(rec)}</option>
                  {/each}
                {/if}
              {:else}
                <option value="default">{tf("docs.table_ref.target_default_view")}</option>
                {#each views as vw (vw.view_uid)}
                  <option value={vw.view_uid}>{vw.name}</option>
                {/each}
              {/if}
            </select>
          </div>

          <div class="tref-field tref-field--full">
            <label for="tref-mode-select">{tf("docs.table_ref.mode_label")}</label>
            <select
              id="tref-mode-select"
              class="nk-input"
              bind:value={selectedMode}
              disabled={busy}
              data-testid="doc-tref-mode-select"
            >
              <option value="live">{tf("docs.table_ref.mode_live_option")}</option>
              <option value="snapshot">{tf("docs.table_ref.mode_snapshot_option")}</option>
            </select>
          </div>
        </div>

        <div class="tref-form-actions">
          <button
            type="submit"
            class="nk-button nk-button-primary"
            disabled={busy || loadingTargets || !selectedTableUid || !selectedTargetUid}
            data-testid="doc-tref-insert-btn"
          >
            <Icon name="plus" size={14} />
            <span>{tf("docs.table_ref.insert_btn")}</span>
          </button>
        </div>
      {/if}
    </form>
  {/if}

  {#if errorMsg}
    <div class="nk-alert-error" role="alert">{errorMsg}</div>
  {/if}

  <div class="tref-list" data-testid="doc-table-refs-list">
    {#if loadingRefs && tableRefs.length === 0}
      <p class="nk-muted tref-empty-note">{tf("docs.table_ref.loading")}</p>
    {:else if tableRefs.length === 0}
      <p class="nk-muted tref-empty-note">{tf("docs.table_ref.empty")}</p>
    {:else}
      {#each tableRefs as ref (ref.ref_uid)}
        <article
          class="tref-card"
          data-testid={`doc-tref-card-${ref.ref_uid}`}
          data-ref-mode={ref.ref_mode}
          data-target-kind={ref.target_kind}
          data-ref-status={ref.status}
          data-source-updated={ref.source_updated ? "true" : "false"}
        >
          <header class="tref-card-header">
            <div class="tref-badges">
              <span class={ref.ref_mode === "live" ? "nk-badge nk-badge--accent" : "nk-badge nk-badge--muted"}>
                {ref.ref_mode === "live" ? tf("docs.table_ref.mode_live") : tf("docs.table_ref.mode_snapshot")}
              </span>
              <span class="nk-badge nk-badge--muted">
                {ref.target_kind === "record" ? tf("docs.table_ref.kind_record") : tf("docs.table_ref.kind_view")}
              </span>
              <span class="nk-badge nk-badge--muted tref-ver-badge">
                {tf("docs.table_ref.version_badge", { version: ref.source_version })}
              </span>
              {#if getRefHeaderTitle(ref)}
                <strong class="tref-card-title">{getRefHeaderTitle(ref)}</strong>
              {/if}
            </div>

            {#if canWrite}
              <button
                type="button"
                class="nk-btn-ghost tref-delete-btn"
                disabled={busy}
                onclick={() => void handleDeleteRef(ref.ref_uid)}
                data-testid={`doc-tref-delete-${ref.ref_uid}`}
              >
                {tf("docs.table_ref.delete_btn")}
              </button>
            {/if}
          </header>

          {#if ref.status === "unauthorized"}
            <div class="nk-alert-error tref-status-box" role="status" data-testid={`doc-tref-unauthorized-${ref.ref_uid}`}>
              {tf("docs.table_ref.unauthorized_placeholder")}
            </div>
          {:else if ref.status === "source_deleted"}
            <div class="tref-warn-banner" role="status" data-testid={`doc-tref-deleted-${ref.ref_uid}`}>
              {ref.ref_mode === "snapshot" && ref.data
                ? tf("docs.table_ref.source_deleted_snapshot_note")
                : tf("docs.table_ref.source_deleted_banner")}
            </div>
            {#if ref.ref_mode === "snapshot" && ref.data}
              {#if ref.target_kind === "record"}
                {@const entries = getRecordEntries(ref.data)}
                <dl class="tref-kv-list">
                  {#each entries as entry (entry.key)}
                    <div class="tref-kv-row">
                      <dt>{entry.label}</dt>
                      <dd>{entry.display}</dd>
                    </div>
                  {/each}
                </dl>
              {:else}
                {@const cols = getViewColumns(ref.data)}
                {@const rows = ref.data.rows ?? []}
                <p class="nk-muted tref-row-count">
                  {tf("docs.table_ref.row_count", { count: ref.data.row_count ?? rows.length })}
                </p>
                {#if rows.length === 0}
                  <p class="nk-muted">{tf("docs.table_ref.empty_rows")}</p>
                {:else}
                  <div class="tref-table-wrap">
                    <table class="tref-table">
                      <thead>
                        <tr>
                          {#each cols as col (col.key)}
                            <th scope="col">{col.label}</th>
                          {/each}
                        </tr>
                      </thead>
                      <tbody>
                        {#each rows as row (row.record_uid)}
                          <tr>
                            {#each cols as col (col.key)}
                              <td>{formatCellDisplay(row.values?.[col.key])}</td>
                            {/each}
                          </tr>
                        {/each}
                      </tbody>
                    </table>
                  </div>
                {/if}
              {/if}
            {/if}
            {#if ref.redacted_field_uids && ref.redacted_field_uids.length > 0}
              <p class="tref-redacted-note" data-testid={`doc-tref-redacted-note-${ref.ref_uid}`}>
                {tf("docs.table_ref.redacted_notice", { count: ref.redacted_field_uids.length })}
              </p>
            {/if}
          {:else}
            {#if ref.ref_mode === "snapshot" && ref.source_updated}
              <div class="tref-stale-banner" role="status" data-testid={`doc-tref-stale-${ref.ref_uid}`}>
                <span>
                  {tf("docs.table_ref.stale_banner", {
                    from: ref.source_version,
                    to: ref.current_source_version ?? ref.source_version,
                  })}
                </span>
                {#if canWrite}
                  <button
                    type="button"
                    class="nk-button tref-refresh-btn"
                    disabled={busy}
                    onclick={() => void handleRefreshSnapshot(ref.ref_uid)}
                    data-testid={`doc-tref-refresh-${ref.ref_uid}`}
                  >
                    {tf("docs.table_ref.refresh_btn")}
                  </button>
                {/if}
              </div>
            {/if}

            {#if ref.data}
              {#if ref.target_kind === "record"}
                {@const entries = getRecordEntries(ref.data)}
                <dl class="tref-kv-list">
                  {#each entries as entry (entry.key)}
                    <div class="tref-kv-row">
                      <dt>{entry.label}</dt>
                      <dd>{entry.display}</dd>
                    </div>
                  {/each}
                </dl>
              {:else}
                {@const cols = getViewColumns(ref.data)}
                {@const rows = ref.data.rows ?? []}
                <p class="nk-muted tref-row-count">
                  {tf("docs.table_ref.row_count", { count: ref.data.row_count ?? rows.length })}
                </p>
                {#if rows.length === 0}
                  <p class="nk-muted">{tf("docs.table_ref.empty_rows")}</p>
                {:else}
                  <div class="tref-table-wrap">
                    <table class="tref-table">
                      <thead>
                        <tr>
                          {#each cols as col (col.key)}
                            <th scope="col">{col.label}</th>
                          {/each}
                        </tr>
                      </thead>
                      <tbody>
                        {#each rows as row (row.record_uid)}
                          <tr>
                            {#each cols as col (col.key)}
                              <td>{formatCellDisplay(row.values?.[col.key])}</td>
                            {/each}
                          </tr>
                        {/each}
                      </tbody>
                    </table>
                  </div>
                {/if}
              {/if}
            {/if}

            {#if ref.redacted_field_uids && ref.redacted_field_uids.length > 0}
              <p class="tref-redacted-note" data-testid={`doc-tref-redacted-note-${ref.ref_uid}`}>
                {tf("docs.table_ref.redacted_notice", { count: ref.redacted_field_uids.length })}
              </p>
            {/if}
          {/if}
        </article>
      {/each}
    {/if}
  </div>
</section>

<style>
  .tref-panel {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }

  .tref-panel-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 0.5rem;
  }

  .tref-panel-title {
    margin: 0;
    font-size: 0.88rem;
    font-weight: 600;
    color: var(--nk-text);
  }

  .tref-reload-btn {
    padding: 0.25rem 0.5rem;
    font-size: 0.78rem;
  }

  .tref-empty-note {
    margin: 0.25rem 0;
    font-size: 0.85rem;
  }

  .tref-form {
    padding: 0.85rem;
    border: 1px solid var(--nk-hairline);
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
  }

  .tref-form-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 0.65rem;
  }

  .tref-field {
    display: flex;
    flex-direction: column;
    gap: 0.28rem;
    min-width: 0;
  }

  .tref-field--full {
    grid-column: 1 / -1;
  }

  .tref-field label {
    font-size: 0.78rem;
    font-weight: 550;
    color: var(--nk-text-muted);
  }

  .tref-form-actions {
    margin-top: 0.75rem;
    display: flex;
    justify-content: flex-end;
  }

  .tref-list {
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .tref-card {
    padding: 0.85rem;
    border: 1px solid var(--nk-hairline);
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
  }

  .tref-card-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 0.5rem;
    flex-wrap: wrap;
    margin-bottom: 0.6rem;
  }

  .tref-badges {
    display: flex;
    align-items: center;
    gap: 0.35rem;
    flex-wrap: wrap;
  }

  .tref-ver-badge {
    font-family: var(--nk-font-mono);
  }

  .tref-card-title {
    color: var(--nk-text);
    font-size: 0.88rem;
    font-weight: 600;
  }

  .tref-delete-btn {
    padding: 0.2rem 0.5rem;
    font-size: 0.78rem;
    color: var(--nk-danger);
  }

  .tref-status-box {
    margin-bottom: 0;
  }

  .tref-stale-banner,
  .tref-warn-banner {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 0.6rem;
    flex-wrap: wrap;
    padding: 0.55rem 0.75rem;
    margin-bottom: 0.6rem;
    border-radius: var(--nk-radius-sm);
    background: var(--nk-warning-bg);
    border: 1px solid var(--nk-warning-border);
    color: var(--nk-warning);
    font-size: 0.82rem;
  }

  .tref-refresh-btn {
    padding: 0.25rem 0.6rem;
    font-size: 0.78rem;
  }

  .tref-kv-list {
    margin: 0;
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(140px, 1fr));
    gap: 0.45rem;
  }

  .tref-kv-row {
    padding: 0.45rem 0.6rem;
    border: 1px solid var(--nk-hairline);
    border-radius: var(--nk-radius-sm);
    background: var(--nk-surface-subtle);
  }

  .tref-kv-row dt {
    font-size: 0.75rem;
    font-weight: 550;
    color: var(--nk-text-muted);
    margin-bottom: 0.12rem;
  }

  .tref-kv-row dd {
    margin: 0;
    font-size: 0.86rem;
    color: var(--nk-text);
    word-break: break-word;
  }

  .tref-row-count {
    margin: 0 0 0.4rem;
    font-size: 0.78rem;
  }

  .tref-table-wrap {
    overflow-x: auto;
    border: 1px solid var(--nk-hairline);
    border-radius: var(--nk-radius-sm);
  }

  .tref-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.83rem;
  }

  .tref-table th,
  .tref-table td {
    padding: 0.42rem 0.6rem;
    border-bottom: 1px solid var(--nk-hairline);
    text-align: left;
    color: var(--nk-text);
  }

  .tref-table tr:last-child td {
    border-bottom: none;
  }

  .tref-table th {
    background: var(--nk-surface-subtle);
    font-weight: 600;
    color: var(--nk-text-muted);
    font-size: 0.78rem;
  }

  .tref-redacted-note {
    margin: 0.5rem 0 0;
    font-size: 0.78rem;
    color: var(--nk-text-muted);
  }
</style>

<script lang="ts">
  import SlideDrawer from "../ui/SlideDrawer.svelte";
  import Icon from "../ui/Icon.svelte";
  import type { MessageParams } from "../i18n/index";

  type Translator = (id: string, params?: MessageParams) => string;

  export interface DocVersionEntry {
    version_no: number;
    save_kind: string;
    snapshot_name: string | null;
    has_compressed_snapshot: boolean;
    uncompressed_bytes: number | null;
    compressed_bytes: number | null;
    author_uid: string;
    created_at_ms: number;
  }

  export interface DocDiffItem {
    block_uid: string;
    change: string;
    before_text: string | null;
    after_text: string | null;
  }

  export interface DocDiff {
    from_version: number;
    to_version: number;
    title_changed: boolean;
    from_title: string;
    to_title: string;
    items: DocDiffItem[];
  }

  let {
    open = $bindable(false),
    tf,
    currentVersion,
    canEdit,
    versions,
    snapshotName = $bindable(""),
    activeDiff,
    onSaveNamed,
    onShowDiff,
    onClearDiff,
    onRestore,
  }: {
    open?: boolean;
    tf: Translator;
    currentVersion: number;
    canEdit: boolean;
    versions: DocVersionEntry[];
    snapshotName?: string;
    activeDiff: DocDiff | null;
    onSaveNamed: () => void;
    onShowDiff: (versionNo: number) => void;
    onClearDiff: () => void;
    onRestore: (versionNo: number) => void;
  } = $props();

  function formatKind(kind: string): string {
    if (kind === "manual") return tf("docs.version_kind_manual");
    if (kind === "auto") return tf("docs.version_kind_auto");
    if (kind === "named") return tf("docs.version_kind_named");
    if (kind === "restore") return tf("docs.version_kind_restore");
    return kind;
  }

  function formatTime(ms: number): string {
    if (!ms) return "";
    try {
      const d = new Date(ms);
      return d.toLocaleString(undefined, {
        month: "short",
        day: "numeric",
        hour: "2-digit",
        minute: "2-digit",
      });
    } catch {
      return "";
    }
  }
</script>

<SlideDrawer
  bind:open
  title={tf("docs.versions_title")}
  subtitle={tf("docs.version_label", { version: currentVersion })}
  width="30rem"
  testid="doc-versions-panel"
  closeLabel={tf("docs.close_btn")}
>
  {#if canEdit}
    <form
      class="dv-named-box"
      onsubmit={(e) => {
        e.preventDefault();
        if (snapshotName.trim()) onSaveNamed();
      }}
    >
      <label class="dv-section-label" for="doc-snapshot-name-input">
        {tf("docs.named_version_section")}
      </label>
      <div class="dv-named-row">
        <input
          id="doc-snapshot-name-input"
          class="nk-input"
          type="text"
          aria-label={tf("docs.snapshot_name_placeholder")}
          placeholder={tf("docs.snapshot_name_placeholder")}
          bind:value={snapshotName}
          data-testid="doc-snapshot-name-input"
        />
        <button
          type="submit"
          class="nk-button nk-button-primary"
          disabled={!snapshotName.trim()}
          data-testid="doc-snapshot-save-btn"
        >
          {tf("docs.snapshot_save_btn")}
        </button>
      </div>
    </form>
  {/if}

  {#if activeDiff}
    <div class="dv-diff-card" data-testid="doc-diff-box">
      <div class="dv-diff-head">
        <h3>{tf("docs.diff_title", { from: activeDiff.from_version, to: activeDiff.to_version })}</h3>
        <button
          type="button"
          class="nk-icon-btn nk-icon-btn--sm"
          aria-label={tf("docs.close_btn")}
          onclick={onClearDiff}
        >
          <Icon name="close" size={14} />
        </button>
      </div>
      {#if activeDiff.items.length === 0}
        <p class="nk-muted dv-diff-empty">{tf("docs.diff_empty")}</p>
      {:else}
        <ul class="dv-diff-list">
          {#each activeDiff.items as item (item.block_uid + item.change)}
            <li class="dv-diff-item">
              <span class="nk-badge nk-badge--muted">{item.change}</span>
              <div class="dv-diff-texts">
                {#if item.before_text}
                  <div class="dv-diff-before">- {item.before_text}</div>
                {/if}
                {#if item.after_text}
                  <div class="dv-diff-after">+ {item.after_text}</div>
                {/if}
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  {/if}

  {#if versions.length === 0}
    <p class="nk-muted">{tf("docs.versions_empty")}</p>
  {:else}
    <ul class="dv-list">
      {#each versions as v (v.version_no)}
        <li class="dv-item" data-testid={`doc-ver-${v.version_no}`}>
          <div class="dv-item-main">
            <div class="dv-item-top">
              <strong class="dv-ver-no">v{v.version_no}</strong>
              <span class="nk-badge nk-badge--muted">{formatKind(v.save_kind)}</span>
              {#if v.version_no === currentVersion}
                <span class="nk-badge nk-badge--accent">{tf("docs.version_current_badge")}</span>
              {/if}
              {#if v.has_compressed_snapshot}
                <span class="nk-badge nk-badge--muted">{tf("docs.version_snapshot_badge")}</span>
              {/if}
            </div>
            {#if v.snapshot_name}
              <div class="dv-snapshot-name">{v.snapshot_name}</div>
            {/if}
            {#if v.created_at_ms}
              <div class="dv-time">{formatTime(v.created_at_ms)}</div>
            {/if}
          </div>
          <div class="dv-item-actions">
            {#if v.version_no !== currentVersion}
              <button
                type="button"
                class="nk-btn-ghost dv-action-btn"
                onclick={() => onShowDiff(v.version_no)}
                data-testid={`doc-diff-${v.version_no}`}
              >
                {tf("docs.version_diff_btn")}
              </button>
            {/if}
            {#if canEdit && v.version_no !== currentVersion}
              <button
                type="button"
                class="nk-btn-ghost dv-action-btn"
                onclick={() => onRestore(v.version_no)}
                data-testid={`doc-restore-${v.version_no}`}
              >
                {tf("docs.version_restore_btn")}
              </button>
            {/if}
          </div>
        </li>
      {/each}
    </ul>
  {/if}
</SlideDrawer>

<style>
  .dv-named-box {
    padding: 0.85rem;
    margin-bottom: 1rem;
    border-radius: var(--nk-radius);
    border: 1px solid var(--nk-hairline);
    background: var(--nk-surface-subtle);
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }

  .dv-section-label {
    font-size: 0.82rem;
    font-weight: 600;
    color: var(--nk-text);
  }

  .dv-named-row {
    display: flex;
    gap: 0.5rem;
    align-items: center;
  }

  .dv-named-row .nk-input {
    flex: 1 1 auto;
    min-width: 0;
  }

  .dv-named-row .nk-button {
    flex-shrink: 0;
  }

  .dv-diff-card {
    margin-bottom: 1rem;
    padding: 0.85rem;
    border-radius: var(--nk-radius);
    border: 1px solid var(--nk-hairline);
    background: var(--nk-surface-subtle);
  }

  .dv-diff-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    margin-bottom: 0.5rem;
  }

  .dv-diff-head h3 {
    margin: 0;
    font-size: 0.88rem;
    font-weight: 600;
  }

  .dv-diff-empty {
    margin: 0;
    font-size: 0.84rem;
  }

  .dv-diff-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }

  .dv-diff-item {
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
    padding: 0.5rem 0.65rem;
    border-radius: var(--nk-radius-sm);
    background: transparent;
    border: 1px solid var(--nk-hairline);
    font-size: 0.82rem;
  }

  .dv-diff-texts {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
    word-break: break-word;
  }

  .dv-diff-before {
    color: var(--nk-danger);
    background: var(--nk-danger-bg);
    padding: 0.18rem 0.4rem;
    border-radius: 4px;
  }

  .dv-diff-after {
    color: var(--nk-success);
    background: var(--nk-success-bg);
    padding: 0.18rem 0.4rem;
    border-radius: 4px;
  }

  .dv-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }

  .dv-item {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 0.75rem;
    padding: 0.72rem 0.85rem;
    border-radius: var(--nk-radius);
    border: 1px solid var(--nk-hairline);
    background: var(--nk-surface-subtle);
  }

  .dv-item-main {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 0.24rem;
  }

  .dv-item-top {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.35rem;
  }

  .dv-ver-no {
    font-size: 0.9rem;
    font-family: var(--nk-font-mono);
    color: var(--nk-text);
  }

  .dv-snapshot-name {
    font-size: 0.86rem;
    font-weight: 550;
    color: var(--nk-text);
  }

  .dv-time {
    font-size: 0.76rem;
    color: var(--nk-text-muted);
  }

  .dv-item-actions {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
    flex-shrink: 0;
  }

  .dv-action-btn {
    padding: 0.25rem 0.5rem;
    font-size: 0.8rem;
  }
</style>

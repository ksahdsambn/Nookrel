<script lang="ts">
  import SlideDrawer from "../ui/SlideDrawer.svelte";
  import DocTableRefsPanel from "./DocTableRefsPanel.svelte";
  import type { MessageParams } from "../i18n/index";

  type Translator = (id: string, params?: MessageParams) => string;
  export type CollabTab = "table_refs" | "comments" | "links";

  export interface DocLinkItem {
    link_uid: string;
    target_type: string;
    target_uid: string;
    ref_mode: string;
    live_status: string;
    live_title: string | null;
    snapshot_title: string;
    source_updated: boolean;
  }

  export interface DocBacklinkItem {
    link_uid: string;
    source_doc_uid: string;
    source_doc_title: string;
  }

  export interface DocCommentItem {
    comment_uid: string;
    block_uid: string;
    anchor_stale: boolean;
    quote_excerpt: string;
    body: string;
    status: string;
  }

  let {
    open = $bindable(false),
    activeTab = $bindable<CollabTab>("table_refs"),
    tf,
    projectUid,
    docUid,
    canWrite,
    defaultBlockUid = "",
    tableRefsCount = 0,
    docLinks,
    docBacklinks,
    docComments,
    newLinkTarget = $bindable(""),
    newCommentBody = $bindable(""),
    onAddLink,
    onAddComment,
    onToggleCommentResolved,
    onTableRefsChanged,
  }: {
    open?: boolean;
    activeTab?: CollabTab;
    tf: Translator;
    projectUid: string;
    docUid: string;
    canWrite: boolean;
    defaultBlockUid?: string;
    tableRefsCount?: number;
    docLinks: DocLinkItem[];
    docBacklinks: DocBacklinkItem[];
    docComments: DocCommentItem[];
    newLinkTarget?: string;
    newCommentBody?: string;
    onAddLink: () => void;
    onAddComment: () => void;
    onToggleCommentResolved: (commentUid: string, currentlyResolved: boolean) => void;
    onTableRefsChanged: (nextCount?: number) => void;
  } = $props();
</script>

<SlideDrawer
  bind:open
  title={tf("docs.drawer_collab_title")}
  width="34rem"
  testid="doc-collab-drawer"
  closeLabel={tf("docs.close_btn")}
>
  <div class="dc-tabs nk-pill-tabs" role="tablist" aria-label={tf("docs.drawer_collab_title")}>
    <button
      type="button"
      role="tab"
      class="nk-pill-tab"
      class:is-active={activeTab === "table_refs"}
      aria-selected={activeTab === "table_refs"}
      onclick={() => (activeTab = "table_refs")}
      data-testid="doc-collab-tab-refs"
    >
      {tf("docs.tab_table_refs")}
      {#if tableRefsCount > 0}
        <span class="nk-badge nk-badge--muted">{tableRefsCount}</span>
      {/if}
    </button>
    <button
      type="button"
      role="tab"
      class="nk-pill-tab"
      class:is-active={activeTab === "comments"}
      aria-selected={activeTab === "comments"}
      onclick={() => (activeTab = "comments")}
      data-testid="doc-collab-tab-comments"
    >
      {tf("docs.tab_comments")}
      {#if docComments.length > 0}
        <span class="nk-badge nk-badge--muted">{docComments.length}</span>
      {/if}
    </button>
    <button
      type="button"
      role="tab"
      class="nk-pill-tab"
      class:is-active={activeTab === "links"}
      aria-selected={activeTab === "links"}
      onclick={() => (activeTab = "links")}
      data-testid="doc-collab-tab-links"
    >
      {tf("docs.tab_links")}
      {#if docLinks.length + docBacklinks.length > 0}
        <span class="nk-badge nk-badge--muted">{docLinks.length + docBacklinks.length}</span>
      {/if}
    </button>
  </div>

  <div class="dc-body">
    {#if activeTab === "table_refs"}
      <DocTableRefsPanel
        {tf}
        {projectUid}
        {docUid}
        {canWrite}
        {defaultBlockUid}
        onRefsChanged={onTableRefsChanged}
      />
    {:else if activeTab === "comments"}
      <div class="dc-section" data-testid="doc-comments-panel">
        {#if canWrite}
          <form
            class="dc-inline-form"
            onsubmit={(e) => {
              e.preventDefault();
              onAddComment();
            }}
          >
            <input
              class="nk-input"
              type="text"
              aria-label={tf("docs.comment_placeholder")}
              placeholder={tf("docs.comment_placeholder")}
              bind:value={newCommentBody}
              data-testid="doc-comment-input"
            />
            <button
              type="submit"
              class="nk-button nk-button-primary"
              disabled={!newCommentBody.trim()}
              data-testid="doc-comment-add-btn"
            >
              {tf("docs.comment_add_btn")}
            </button>
          </form>
        {/if}

        {#if docComments.length === 0}
          <p class="nk-muted dc-empty">{tf("docs.comments_empty")}</p>
        {:else}
          <ul class="dc-list" data-testid="doc-comments-list">
            {#each docComments as cm (cm.comment_uid)}
              <li class="dc-card" class:is-resolved={cm.status === "resolved"} data-testid={`doc-cmt-${cm.comment_uid}`}>
                <div class="dc-card-body">
                  <p class="dc-comment-text">{cm.body}</p>
                  {#if cm.anchor_stale}
                    <span class="nk-muted dc-stale-note">{tf("docs.comment_anchor_stale")}</span>
                  {/if}
                </div>
                {#if canWrite}
                  <button
                    type="button"
                    class="nk-btn-ghost dc-resolve-btn"
                    onclick={() => onToggleCommentResolved(cm.comment_uid, cm.status === "resolved")}
                    data-testid={`doc-cmt-toggle-${cm.comment_uid}`}
                  >
                    {cm.status === "resolved" ? tf("docs.comment_reopen") : tf("docs.comment_resolve")}
                  </button>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
      </div>
    {:else}
      <div class="dc-section" data-testid="doc-links-panel">
        {#if canWrite}
          <form
            class="dc-inline-form"
            onsubmit={(e) => {
              e.preventDefault();
              onAddLink();
            }}
          >
            <input
              class="nk-input"
              type="text"
              aria-label={tf("docs.link_target_placeholder")}
              placeholder={tf("docs.link_target_placeholder")}
              bind:value={newLinkTarget}
              data-testid="doc-link-target-input"
            />
            <button
              type="submit"
              class="nk-button nk-button-primary"
              disabled={!newLinkTarget.trim()}
              data-testid="doc-link-add-btn"
            >
              {tf("docs.link_add_btn")}
            </button>
          </form>
        {/if}

        <h3 class="dc-subhead">{tf("docs.links_title")}</h3>
        {#if docLinks.length === 0}
          <p class="nk-muted dc-empty">{tf("docs.links_empty")}</p>
        {:else}
          <ul class="dc-list" data-testid="doc-links-list">
            {#each docLinks as lnk (lnk.link_uid)}
              <li class="dc-card">
                <span class="nk-badge nk-badge--muted">{lnk.target_type}</span>
                <span class="dc-link-title">{lnk.live_title ?? lnk.snapshot_title}</span>
                <span class="nk-muted dc-link-status">{lnk.live_status}</span>
              </li>
            {/each}
          </ul>
        {/if}

        <h3 class="dc-subhead">{tf("docs.backlinks_title")}</h3>
        {#if docBacklinks.length === 0}
          <p class="nk-muted dc-empty">{tf("docs.backlinks_empty")}</p>
        {:else}
          <ul class="dc-list" data-testid="doc-backlinks-list">
            {#each docBacklinks as bl (bl.link_uid)}
              <li class="dc-card">
                <span class="dc-link-title">{bl.source_doc_title}</span>
              </li>
            {/each}
          </ul>
        {/if}
      </div>
    {/if}
  </div>
</SlideDrawer>

<style>
  .dc-tabs {
    width: 100%;
    padding-bottom: 0.75rem;
    margin-bottom: 0.9rem;
    border-bottom: 1px solid var(--nk-hairline);
  }

  .dc-body {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }

  .dc-section {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }

  .dc-inline-form {
    display: flex;
    gap: 0.5rem;
    align-items: center;
  }

  .dc-inline-form .nk-input {
    flex: 1 1 auto;
    min-width: 0;
  }

  .dc-inline-form .nk-button {
    flex-shrink: 0;
  }

  .dc-subhead {
    margin: 0.4rem 0 0;
    font-size: 0.82rem;
    font-weight: 600;
    color: var(--nk-text-muted);
    letter-spacing: 0.01em;
  }

  .dc-empty {
    margin: 0.25rem 0;
    font-size: 0.85rem;
  }

  .dc-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }

  .dc-card {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.65rem;
    padding: 0.65rem 0.8rem;
    border: 1px solid var(--nk-hairline);
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
  }

  .dc-card.is-resolved {
    opacity: 0.65;
  }

  .dc-card-body {
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
  }

  .dc-comment-text {
    margin: 0;
    font-size: 0.88rem;
    color: var(--nk-text);
    word-break: break-word;
  }

  .dc-stale-note {
    font-size: 0.76rem;
  }

  .dc-resolve-btn {
    padding: 0.25rem 0.55rem;
    font-size: 0.78rem;
    flex-shrink: 0;
  }

  .dc-link-title {
    flex: 1 1 auto;
    min-width: 0;
    font-size: 0.88rem;
    color: var(--nk-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .dc-link-status {
    font-size: 0.76rem;
    flex-shrink: 0;
  }
</style>

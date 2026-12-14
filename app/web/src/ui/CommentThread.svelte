<script lang="ts">
  import { apiRequest, type ApiError } from "../api/client";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface CommentItem {
    comment_uid: string;
    parent_comment_uid: string | null;
    anchor_kind: string | null;
    anchor_ref: string | null;
    anchor_quote: string;
    anchor_invalidated: boolean;
    anchor_invalidated_reason: string;
    body: string;
    author_uid: string;
    author_display_name: string;
    mentioned_uids: string[];
    edited: boolean;
    deleted: boolean;
  }

  interface ThreadResponse {
    watching: boolean;
    watcher_count: number;
    comments: CommentItem[];
  }

  let {
    t,
    projectUid,
    resourceType,
    resourceUid,
    canWrite,
  }: {
    t: Translator;
    projectUid: string;
    resourceType: "task" | "file" | "doc" | "record" | "workbook";
    resourceUid: string;
    canWrite: boolean;
  } = $props();

  let thread = $state<ThreadResponse>({ watching: false, watcher_count: 0, comments: [] });
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let bodyInput = $state("");
  let anchorRefInput = $state("");
  let anchorQuoteInput = $state("");
  let replyToUid = $state<string | null>(null);
  let editingUid = $state<string | null>(null);
  let editBodyInput = $state("");

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      return t((err as ApiError).message_id);
    }
    return t("system.error.internal");
  }

  async function loadThread(): Promise<void> {
    errorMsg = null;
    try {
      thread = await apiRequest<ThreadResponse>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/comments?resource_type=${encodeURIComponent(resourceType)}&resource_uid=${encodeURIComponent(resourceUid)}`,
      );
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function handleToggleWatch(): Promise<void> {
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/watch`, {
        method: "POST",
        csrf: true,
        body: {
          resource_type: resourceType,
          resource_uid: resourceUid,
          watch: !thread.watching,
        },
      });
      await loadThread();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleCreateComment(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (!bodyInput.trim()) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/comments`, {
        method: "POST",
        csrf: true,
        body: {
          resource_type: resourceType,
          resource_uid: resourceUid,
          parent_comment_uid: replyToUid,
          anchor_kind: anchorRefInput.trim() ? "location" : null,
          anchor_ref: anchorRefInput.trim() || null,
          anchor_quote: anchorQuoteInput.trim(),
          body: bodyInput.trim(),
        },
      });
      bodyInput = "";
      anchorRefInput = "";
      anchorQuoteInput = "";
      replyToUid = null;
      await loadThread();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  function startEdit(c: CommentItem): void {
    editingUid = c.comment_uid;
    editBodyInput = c.body;
  }

  async function handleSaveEdit(commentUid: string): Promise<void> {
    if (!editBodyInput.trim()) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/comments/${encodeURIComponent(commentUid)}`,
        { method: "POST", csrf: true, body: { body: editBodyInput.trim() } },
      );
      editingUid = null;
      editBodyInput = "";
      await loadThread();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  async function handleDelete(commentUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/comments/${encodeURIComponent(commentUid)}/delete`,
        { method: "POST", csrf: true, body: {} },
      );
      await loadThread();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  $effect(() => {
    void resourceUid;
    void loadThread();
  });
</script>

<div data-testid="task-comments-section">
  <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
    <h3>{t("comment.thread.heading")}</h3>
    <button
      type="button"
      class="nk-button"
      disabled={busy}
      aria-pressed={thread.watching}
      data-testid="toggle-watch-btn"
      onclick={() => void handleToggleWatch()}
    >
      {thread.watching ? t("comment.thread.unwatch") : t("comment.thread.watch")} ({thread.watcher_count})
    </button>
  </div>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="comments-error">{errorMsg}</div>
  {/if}

  {#if thread.comments.length > 0}
    <ul class="nk-list" data-testid="comments-list">
      {#each thread.comments as c (c.comment_uid)}
        <li
          class="nk-list-item"
          style={c.parent_comment_uid ? "margin-left: 1rem;" : ""}
          data-testid={`comment-row-${c.comment_uid}`}
        >
          <div>
            <strong>{c.author_display_name}</strong>
            {#if c.edited && !c.deleted}
              <span class="nk-muted">({t("comment.thread.edited")})</span>
            {/if}

            {#if c.anchor_ref}
              <div class="nk-muted" data-testid={`comment-anchor-${c.comment_uid}`}>
                {#if c.anchor_invalidated}
                  <span class="nk-badge" data-testid={`anchor-invalid-${c.comment_uid}`}>
                    {t("comment.thread.anchor_invalid")}
                  </span>
                {/if}
                <span>[{c.anchor_ref}] {c.anchor_quote}</span>
              </div>
            {/if}

            {#if c.deleted}
              <p class="nk-muted" data-testid={`comment-deleted-${c.comment_uid}`}>
                {t("comment.thread.deleted_tombstone")}
              </p>
            {:else if editingUid === c.comment_uid}
              <div class="nk-row" style="margin-top: 0.25rem;">
                <input
                  class="nk-input"
                  type="text"
                  aria-label={t("comment.thread.edit")}
                  data-testid={`comment-edit-input-${c.comment_uid}`}
                  bind:value={editBodyInput}
                />
                <button
                  type="button"
                  class="nk-button nk-button-primary"
                  disabled={busy}
                  data-testid={`comment-save-edit-${c.comment_uid}`}
                  onclick={() => void handleSaveEdit(c.comment_uid)}
                >
                  {t("comment.thread.save")}
                </button>
              </div>
            {:else}
              <p style="margin: 0.25rem 0;" data-testid={`comment-body-${c.comment_uid}`}>{c.body}</p>
            {/if}

            {#if canWrite && !c.deleted}
              <div class="nk-row">
                <button
                  type="button"
                  class="nk-button"
                  data-testid={`comment-reply-btn-${c.comment_uid}`}
                  onclick={() => (replyToUid = c.comment_uid)}
                >
                  {t("comment.thread.reply")}
                </button>
                <button
                  type="button"
                  class="nk-button"
                  data-testid={`comment-edit-btn-${c.comment_uid}`}
                  onclick={() => startEdit(c)}
                >
                  {t("comment.thread.edit")}
                </button>
                <button
                  type="button"
                  class="nk-button nk-button-danger"
                  disabled={busy}
                  data-testid={`comment-delete-btn-${c.comment_uid}`}
                  onclick={() => void handleDelete(c.comment_uid)}
                >
                  {t("comment.thread.delete")}
                </button>
              </div>
            {/if}
          </div>
        </li>
      {/each}
    </ul>
  {/if}

  {#if canWrite}
    <form onsubmit={handleCreateComment} data-testid="comment-form" style="margin-top: 0.5rem;">
      {#if replyToUid}
        <div class="nk-muted" style="margin-bottom: 0.25rem;">
          {t("comment.thread.reply")}: {replyToUid}
        </div>
      {/if}
      <div class="nk-field">
        <textarea
          class="nk-input"
          rows="2"
          aria-label={t("comment.thread.placeholder")}
          placeholder={t("comment.thread.placeholder")}
          data-testid="comment-body-input"
          bind:value={bodyInput}
        ></textarea>
      </div>
      <div class="nk-row" style="margin-bottom: 0.35rem;">
        <input
          class="nk-input"
          style="max-width: 10rem;"
          type="text"
          aria-label={t("comment.thread.anchor_ref")}
          placeholder={t("comment.thread.anchor_ref")}
          data-testid="comment-anchor-ref"
          bind:value={anchorRefInput}
        />
        <input
          class="nk-input"
          style="max-width: 14rem;"
          type="text"
          aria-label={t("comment.thread.anchor_quote")}
          placeholder={t("comment.thread.anchor_quote")}
          data-testid="comment-anchor-quote"
          bind:value={anchorQuoteInput}
        />
        <button type="submit" class="nk-button nk-button-primary" disabled={busy} data-testid="comment-submit-btn">
          {t("comment.thread.submit")}
        </button>
      </div>
    </form>
  {/if}
</div>

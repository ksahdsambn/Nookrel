<!--
  T074a: Structured Table Gallery View — cover attachment preview, title & summary fields,
  pagination, and clicking any card opens RecordDetailDrawer.
  Zero hardcoded UI strings: every label resolves through `ft(...)`.
-->
<script lang="ts">
  import { apiRequest, type ApiError } from "../api/client";
  import { spotlight } from "../ui/liquidGlass";
  import type { FieldDef, GalleryViewPayload, Translator } from "./types";

  interface SelectOption {
    id: string;
    label: string;
  }

  let {
    ft,
    projectUid,
    tableUid,
    fields,
    viewUid = null,
    refreshVersion = 0,
    onOpenRecordDetail,
  }: {
    ft: Translator;
    projectUid: string;
    tableUid: string;
    fields: FieldDef[];
    viewUid?: string | null;
    refreshVersion?: number;
    onOpenRecordDetail: (recordUid: string) => void;
  } = $props();

  let gallery = $state<GalleryViewPayload | null>(null);
  let loading = $state(false);
  let errorMsg = $state<string | null>(null);

  let requestSeq = 0;

  const fieldByUid = $derived(
    Object.fromEntries(fields.map((f) => [f.field_uid, f])) as Record<string, FieldDef>,
  );

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      return ft((err as ApiError).message_id);
    }
    return ft("system.error.internal");
  }

  function unwrapGalleryPayload(
    raw: GalleryViewPayload | { gallery?: GalleryViewPayload },
  ): GalleryViewPayload {
    if (raw && typeof raw === "object" && "gallery" in raw && raw.gallery) {
      return raw.gallery;
    }
    return raw as GalleryViewPayload;
  }

  function getSelectOptions(field?: FieldDef): SelectOption[] {
    const raw = field?.config?.options;
    if (!Array.isArray(raw)) return [];
    const out: SelectOption[] = [];
    for (const item of raw) {
      if (item && typeof item === "object" && !Array.isArray(item)) {
        const obj = item as Record<string, unknown>;
        if (typeof obj.id === "string" && typeof obj.label === "string") {
          out.push({ id: obj.id, label: obj.label });
        }
      }
    }
    return out;
  }

  function formatSummaryValue(fieldUid: string, val: unknown): string {
    if (val === null || val === undefined || val === "") return "—";
    if (typeof val === "object" && !Array.isArray(val)) {
      const obj = val as Record<string, unknown>;
      if (obj.__redacted === true) return ft("tables.sensitive.redacted");
      if (
        (typeof obj.amount === "string" || typeof obj.amount === "number") &&
        typeof obj.currency === "string"
      ) {
        return `${obj.currency} ${obj.amount}`;
      }
      if (typeof obj.label === "string" && obj.label.trim() !== "") return obj.label;
      if (typeof obj.ref_uid === "string" && obj.ref_uid.trim() !== "") return obj.ref_uid;
      return JSON.stringify(val);
    }
    const field = fieldByUid[fieldUid];
    if (field?.field_type === "checkbox" || typeof val === "boolean") {
      return val === true || val === "true" ? ft("tables.bool.yes") : ft("tables.bool.no");
    }
    if (field && (field.field_type === "status" || field.field_type === "single_select")) {
      const optId = String(val);
      const matched = getSelectOptions(field).find((o) => o.id === optId);
      return matched ? matched.label : optId;
    }
    if (field?.field_type === "multi_select" && Array.isArray(val)) {
      const opts = new Map(getSelectOptions(field).map((o) => [o.id, o.label]));
      return val.map((item) => opts.get(String(item)) ?? String(item)).join(", ");
    }
    return String(val);
  }

  async function loadGallery(cursor: string | null = null, append = false): Promise<void> {
    const seq = ++requestSeq;
    loading = true;
    errorMsg = null;
    try {
      const qs = new URLSearchParams();
      if (viewUid) qs.set("view_uid", viewUid);
      if (cursor) qs.set("cursor", cursor);
      qs.set("limit", "24");
      const raw = await apiRequest<GalleryViewPayload | { gallery?: GalleryViewPayload }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/views/gallery?${qs.toString()}`,
      );
      if (seq !== requestSeq) return;
      const payload = unwrapGalleryPayload(raw);
      if (append && gallery) {
        const existingUids = new Set(gallery.cards.map((c) => c.record_uid));
        const fresh = payload.cards.filter((c) => !existingUids.has(c.record_uid));
        gallery = {
          ...payload,
          cards: [...gallery.cards, ...fresh],
        };
      } else {
        gallery = payload;
      }
    } catch (err) {
      if (seq !== requestSeq) return;
      errorMsg = formatErr(err);
    } finally {
      if (seq === requestSeq) {
        loading = false;
      }
    }
  }

  $effect(() => {
    void projectUid;
    void tableUid;
    void viewUid;
    void refreshVersion;
    void loadGallery(null, false);
  });

  function handleOpenRecord(recordUid: string): void {
    onOpenRecordDetail(recordUid);
  }

  function handleLoadMore(): void {
    if (!gallery?.next_cursor || loading) return;
    void loadGallery(gallery.next_cursor, true);
  }
</script>

<section
  class="nk-gallery-wrap"
  aria-label={ft("tables.view.gallery")}
  data-testid="table-gallery-view"
>
  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="gallery-error">{errorMsg}</div>
  {/if}

  {#if loading && !gallery}
    <p class="nk-muted">{ft("tables.detail.loading")}</p>
  {:else if gallery && gallery.cards.length === 0}
    <p class="nk-muted" data-testid="gallery-empty">{ft("tables.record_empty")}</p>
  {:else if gallery}
    <div class="nk-gallery-grid">
      {#each gallery.cards as card (card.record_uid)}
        {@const cardTitle = card.title || card.record_uid}
        <article
          class="nk-gallery-card nk-spotlight"
          use:spotlight
          data-testid={`gallery-card-${card.record_uid}`}
        >
          <button
            type="button"
            class="nk-gallery-card-btn"
            data-testid={`gallery-card-open-${card.record_uid}`}
            onclick={() => handleOpenRecord(card.record_uid)}
          >
            <div class="nk-gallery-cover">
              {#if card.cover_url}
                <img
                  src={card.cover_url}
                  alt={card.cover_name || cardTitle || ft("tables.gallery.cover_alt")}
                  loading="lazy"
                />
              {:else}
                <span class="nk-muted">{ft("tables.gallery.no_cover")}</span>
              {/if}
            </div>
            <div class="nk-gallery-body">
              <h2 class="nk-gallery-title">{cardTitle}</h2>
              {#if card.summary.length > 0}
                <dl class="nk-summary-list">
                  {#each card.summary as [fuid, val] (fuid)}
                    <div class="nk-summary-row">
                      <dt>{fieldByUid[fuid]?.name ?? fuid}</dt>
                      <dd>{formatSummaryValue(fuid, val)}</dd>
                    </div>
                  {/each}
                </dl>
              {/if}
            </div>
          </button>
        </article>
      {/each}
    </div>

    {#if gallery.has_more && gallery.next_cursor}
      <div class="nk-gallery-footer">
        <button
          type="button"
          class="nk-button"
          disabled={loading}
          data-testid="gallery-load-more-btn"
          onclick={handleLoadMore}
        >
          {ft("tables.record_load_more")}
        </button>
      </div>
    {/if}
  {/if}
</section>

<style>
  .nk-gallery-wrap {
    display: flex;
    flex-direction: column;
    gap: var(--nk-space-md, 1rem);
  }
  .nk-gallery-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(16rem, 1fr));
    gap: var(--nk-space-md, 1rem);
  }
  .nk-gallery-card {
    background: var(--nk-surface-subtle);
    border: 1px solid var(--glass-border, var(--nk-hairline));
    border-radius: var(--nk-radius-lg, 18px);
    overflow: hidden;
    display: flex;
    transition: background 140ms ease, border-color 140ms ease;
  }
  .nk-gallery-card:hover {
    background: var(--nk-surface-hover);
    border-color: var(--nk-border);
  }
  .nk-gallery-card-btn {
    width: 100%;
    height: 100%;
    display: flex;
    flex-direction: column;
    text-align: left;
    background: transparent;
    border: none;
    padding: 0;
    cursor: pointer;
    color: var(--nk-text, #0f172a);
  }
  .nk-gallery-card-btn:hover .nk-gallery-title {
    color: var(--nk-accent, #1d4ed8);
  }
  .nk-gallery-cover {
    width: 100%;
    height: 10rem;
    background: var(--nk-surface-subtle, #f1f5f9);
    display: grid;
    place-items: center;
    overflow: hidden;
    border-bottom: 1px solid var(--nk-border, #e2e8f0);
  }
  .nk-gallery-cover img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .nk-gallery-body {
    padding: var(--nk-space-sm, 0.75rem);
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
    width: 100%;
    box-sizing: border-box;
  }
  .nk-gallery-title {
    margin: 0;
    font-size: 0.98rem;
    font-weight: 600;
    color: var(--nk-text, #0f172a);
  }
  .nk-summary-list {
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    font-size: 0.84rem;
  }
  .nk-summary-row {
    display: flex;
    justify-content: space-between;
    gap: var(--nk-space-xs, 0.5rem);
  }
  .nk-summary-row dt {
    color: var(--nk-text-muted, #475569);
    flex-shrink: 0;
  }
  .nk-summary-row dd {
    margin: 0;
    color: var(--nk-text, #0f172a);
    text-align: right;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .nk-gallery-footer {
    display: flex;
    justify-content: flex-start;
  }
</style>

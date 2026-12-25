<script lang="ts">
  import { apiRequest } from "../api/client";
  import {
    formatBlueprintError,
    getBlueprintTables,
    makeBlueprintIdempotencyKey,
    summarizeBlueprint,
    type TableBlueprintDetail,
  } from "./tableBlueprintHelpers";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  let {
    t,
    projectUid,
    onClose,
    onCommitted,
  }: {
    t: Translator;
    projectUid: string;
    onClose: () => void;
    onCommitted: (createdTableUids: string[]) => void;
  } = $props();

  let prompt = $state("");
  let preset = $state<"asset_vendor" | "custom">("asset_vendor");
  let includeSamples = $state(true);
  let blueprint = $state<TableBlueprintDetail | null>(null);
  let commitIdempotencyKey = $state("");
  let previewing = $state(false);
  let committing = $state(false);
  let errMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  const tables = $derived(getBlueprintTables(blueprint));
  const summary = $derived(summarizeBlueprint(blueprint));

  function fieldConfigSummary(f: {
    purpose?: string;
    options?: string[];
    formula_expression?: string | null;
    formula_expr?: string | null;
    relation_target_table_key?: string | null;
    relation?: unknown;
  }): string {
    const parts: string[] = [];
    if (f.purpose) parts.push(f.purpose);
    if (Array.isArray(f.options) && f.options.length > 0) parts.push(`[${f.options.join(", ")}]`);
    const formula = f.formula_expression ?? f.formula_expr;
    if (formula) parts.push(`=${formula}`);
    if (f.relation_target_table_key) parts.push(`-> ${f.relation_target_table_key}`);
    return parts.join(" · ") || "-";
  }

  async function handlePreview(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (previewing) return;
    const trimmed = prompt.trim();
    if (!trimmed && preset !== "asset_vendor") return;
    previewing = true;
    errMsg = null;
    infoMsg = null;
    try {
      const idemKey = makeBlueprintIdempotencyKey();
      const res = await apiRequest<{ blueprint: TableBlueprintDetail }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/tables/blueprint/preview`,
        {
          method: "POST",
          csrf: true,
          body: {
            prompt: trimmed || "Create Vendors and Assets tables with fees, relations, formulas, and monthly/due views",
            preset,
            include_samples: includeSamples,
            idempotency_key: idemKey,
          },
        },
      );
      blueprint = res.blueprint;
      commitIdempotencyKey = res.blueprint.idempotency_key || idemKey;
    } catch (e) {
      errMsg = formatBlueprintError(t, e);
    } finally {
      previewing = false;
    }
  }

  async function handleCommit(): Promise<void> {
    if (!blueprint || committing) return;
    committing = true;
    errMsg = null;
    infoMsg = null;
    try {
      const idem = commitIdempotencyKey || blueprint.idempotency_key || makeBlueprintIdempotencyKey();
      commitIdempotencyKey = idem;
      const res = await apiRequest<{
        blueprint: TableBlueprintDetail;
        created_table_uids?: string[];
        created_tables?: Array<{ table_uid: string }>;
      }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/tables/blueprint/${encodeURIComponent(blueprint.blueprint_uid)}/commit`,
        {
          method: "POST",
          csrf: true,
          idempotencyKey: idem,
          body: {
            confirmed: true,
            idempotency_key: idem,
          },
        },
      );
      blueprint = res.blueprint;
      const uids =
        res.created_table_uids ??
        (res.created_tables ?? []).map((x) => x.table_uid);
      infoMsg = t("ai.table_bp.committed_notice");
      onCommitted(uids);
    } catch (e) {
      errMsg = formatBlueprintError(t, e);
    } finally {
      committing = false;
    }
  }
</script>

<section
  class="nk-bp-panel"
  aria-label={t("ai.table_bp.modal_title")}
  data-testid="ai-table-blueprint-modal"
>
  <div class="nk-row" style="justify-content: space-between;">
    <h2 style="margin: 0; font-size: 1.02rem;">{t("ai.table_bp.modal_title")}</h2>
    <button
      type="button"
      class="nk-button"
      data-testid="ai-bp-close-btn"
      onclick={onClose}
    >
      {t("ai.table_bp.close")}
    </button>
  </div>

  <p class="nk-muted" style="margin: 0; font-size: 0.85rem;">{t("ai.table_bp.preview_note")}</p>

  {#if errMsg}
    <p class="nk-alert-error" role="alert" data-testid="ai-bp-error">{errMsg}</p>
  {/if}
  {#if infoMsg}
    <p class="nk-alert-success" role="status" data-testid="ai-bp-notice">{infoMsg}</p>
  {/if}

  <form class="nk-bp-form" onsubmit={handlePreview} data-testid="ai-bp-form">
    <div class="nk-field" style="margin-bottom: 0;">
      <label for="nk-ai-bp-preset">{t("ai.table_bp.preset_label")}</label>
      <select
        id="nk-ai-bp-preset"
        class="nk-input"
        data-testid="ai-bp-preset"
        bind:value={preset}
      >
        <option value="asset_vendor">{t("ai.table_bp.preset_asset_vendor")}</option>
        <option value="custom">{t("ai.table_bp.preset_custom")}</option>
      </select>
    </div>

    <div class="nk-field" style="margin-bottom: 0;">
      <label for="nk-ai-bp-prompt">{t("ai.table_bp.prompt_label")}</label>
      <textarea
        id="nk-ai-bp-prompt"
        class="nk-input"
        rows="2"
        placeholder={t("ai.table_bp.prompt_placeholder")}
        data-testid="ai-bp-prompt"
        bind:value={prompt}
      ></textarea>
    </div>

    <label class="nk-bp-check">
      <input
        type="checkbox"
        data-testid="ai-bp-include-samples"
        bind:checked={includeSamples}
      />
      <span>{t("ai.table_bp.include_samples")}</span>
    </label>

    <div class="nk-row">
      <button
        type="submit"
        class="nk-button nk-button-primary"
        disabled={previewing}
        data-testid="ai-bp-preview-btn"
      >
        {previewing ? t("ai.table_bp.previewing") : t("ai.table_bp.preview_btn")}
      </button>
    </div>
  </form>

  {#if blueprint}
    <div class="nk-bp-preview" data-testid="ai-bp-preview">
      <p class="nk-muted" style="margin: 0;" data-testid="ai-bp-summary">
        {t("ai.table_bp.summary", {
          tables: summary.tables,
          fields: summary.fields,
          relations: summary.relations,
          formulas: summary.formulas,
          views: summary.views,
          samples: summary.samples,
        })}
      </p>

      {#if blueprint.conflicts && blueprint.conflicts.length > 0}
        <div class="nk-bp-warn" role="alert" data-testid="ai-bp-conflicts">
          <strong>{t("ai.table_bp.conflicts_title")}</strong>
          <ul style="margin: 0.25rem 0 0 0; padding-left: 1.1rem; font-size: 0.84rem;">
            {#each blueprint.conflicts as c, idx (`${idx}:${c.message ?? c.detail ?? ""}`)}
              <li>{c.message ?? c.detail ?? ""}</li>
            {/each}
          </ul>
        </div>
      {/if}

      {#each tables as tbl (tbl.table_key)}
        <div class="nk-bp-table-card" data-testid={`ai-bp-table-${tbl.table_key}`}>
          <div class="nk-row" style="justify-content: space-between;">
            <strong>{tbl.name}</strong>
            {#if Array.isArray(tbl.sample_records) && tbl.sample_records.length > 0}
              <span class="nk-bp-sample-pill">
                {t("ai.table_bp.samples_badge", { count: tbl.sample_records.length })}
              </span>
            {/if}
          </div>
          <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
          <div
            class="nk-bp-table-wrap"
            role="region"
            aria-label={tbl.name}
            tabindex="0"
          >
            <table class="nk-bp-table">
              <thead>
                <tr>
                  <th scope="col">{t("ai.table_bp.col_field")}</th>
                  <th scope="col">{t("ai.table_bp.col_type")}</th>
                  <th scope="col">{t("ai.table_bp.col_purpose")}</th>
                </tr>
              </thead>
              <tbody>
                {#each tbl.fields as f, idx (`${idx}:${f.name}`)}
                  <tr>
                    <td>{f.name}</td>
                    <td>{f.field_type}</td>
                    <td>{fieldConfigSummary(f)}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
          {#if Array.isArray(tbl.views) && tbl.views.length > 0}
            <p class="nk-muted" style="margin: 0.35rem 0 0 0; font-size: 0.82rem;">
              {t("ai.table_bp.views_label")}:
              {tbl.views.map((v) => `${v.name} (${v.view_type})`).join(", ")}
            </p>
          {/if}
        </div>
      {/each}

      {#if blueprint.status !== "committed"}
        <div class="nk-row" style="justify-content: flex-end;">
          <button
            type="button"
            class="nk-button nk-button-primary"
            disabled={committing}
            data-testid="ai-bp-commit-btn"
            onclick={() => void handleCommit()}
          >
            {committing ? t("ai.table_bp.committing") : t("ai.table_bp.commit_btn")}
          </button>
        </div>
      {/if}
    </div>
  {/if}
</section>

<style>
  .nk-bp-panel {
    margin: 0.75rem 0;
    padding: 0.8rem;
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: 6px;
    background: var(--nk-bg, #f8fafc);
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .nk-bp-form,
  .nk-bp-preview {
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
  }

  .nk-bp-check {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    font-size: 0.86rem;
  }

  .nk-bp-warn {
    padding: 0.55rem 0.65rem;
    border-radius: 6px;
    background: #fffbeb;
    color: #92400e;
    border: 1px solid #f59e0b;
  }

  .nk-bp-table-card {
    background: var(--nk-surface, #ffffff);
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: 6px;
    padding: 0.6rem;
    display: flex;
    flex-direction: column;
    gap: 0.4rem;
  }

  .nk-bp-sample-pill {
    display: inline-block;
    padding: 0.12rem 0.45rem;
    border-radius: 999px;
    background: #fffbeb;
    color: #92400e;
    border: 1px solid #f59e0b;
    font-size: 0.76rem;
    font-weight: 600;
  }

  .nk-bp-table-wrap {
    overflow-x: auto;
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: 6px;
  }

  .nk-bp-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.82rem;
  }

  .nk-bp-table th,
  .nk-bp-table td {
    text-align: left;
    padding: 0.4rem 0.5rem;
    border-bottom: 1px solid var(--nk-border, #cbd5e1);
  }

  .nk-bp-table thead th {
    background: var(--nk-bg, #f8fafc);
    font-weight: 600;
  }
</style>

<script lang="ts">
  import { apiRequest } from "../api/client";
  import {
    DOC_SELECTION_OPS,
    docSelectionOpLabel,
    formatDocAiError,
    normalizeDataCheckResponse,
    type DocDataCheckResult,
    type DocSelectionOp,
  } from "./docAiHelpers";
  import type { DocBlockDTO } from "../docs/ProseMirrorEditor.svelte";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  let {
    t,
    projectUid,
    mode = "doc",
    docUid = null,
    blocks = [],
    onOpenPlan,
    onClose,
  }: {
    t: Translator;
    projectUid: string;
    mode?: "doc" | "generate";
    docUid?: string | null;
    blocks?: DocBlockDTO[];
    onOpenPlan: (planUid: string) => void;
    onClose: () => void;
  } = $props();

  let selectedBlockUids = $state<string[]>([]);
  let op = $state<DocSelectionOp>("rewrite");
  let instruction = $state("");
  let busySelection = $state(false);
  let busyCheck = $state(false);
  let busyGenerate = $state(false);
  let errMsg = $state<string | null>(null);
  let dataCheckResult = $state<DocDataCheckResult | null>(null);

  $effect(() => {
    void docUid;
    selectedBlockUids = [];
    dataCheckResult = null;
    errMsg = null;
  });

  // Full doc / report generation form
  let genTitle = $state("");
  let genCriteria = $state("");
  let genTableUid = $state("");
  let genAmountFieldUid = $state("");
  let genPrompt = $state("");

  function blockExcerpt(b: DocBlockDTO): string {
    const raw: unknown = b.content;
    let text = "";
    if (Array.isArray(raw)) {
      text = raw
        .map((node) => {
          if (node && typeof node === "object" && "text" in node) {
            return String((node as { text?: unknown }).text ?? "");
          }
          return typeof node === "string" ? node : "";
        })
        .join("")
        .trim();
      if (!text) text = JSON.stringify(raw);
    } else if (raw && typeof raw === "object" && "text" in raw) {
      text = String((raw as { text?: unknown }).text ?? "");
    } else {
      text = String(raw ?? "");
    }
    return text.length > 72 ? `${text.slice(0, 72)}…` : text;
  }

  function toggleBlock(uid: string): void {
    if (selectedBlockUids.includes(uid)) {
      selectedBlockUids = selectedBlockUids.filter((x) => x !== uid);
    } else {
      selectedBlockUids = [...selectedBlockUids, uid];
    }
  }

  async function handleSelectionPreview(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!docUid || busySelection) return;
    if (selectedBlockUids.length === 0) {
      errMsg = t("ai.doc.error.empty_selection");
      return;
    }
    busySelection = true;
    errMsg = null;
    try {
      const res = await apiRequest<{ plan: { plan_uid: string } }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/docs/${encodeURIComponent(docUid)}/selection-edit/preview`,
        {
          method: "POST",
          csrf: true,
          body: {
            selected_block_uids: selectedBlockUids,
            op,
            instruction: instruction.trim() || undefined,
          },
        },
      );
      if (res.plan?.plan_uid) {
        onOpenPlan(res.plan.plan_uid);
      }
    } catch (e) {
      errMsg = formatDocAiError(t, e);
    } finally {
      busySelection = false;
    }
  }

  async function handleDataCheck(): Promise<void> {
    if (!docUid || busyCheck) return;
    busyCheck = true;
    errMsg = null;
    try {
      const raw = await apiRequest<unknown>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/docs/${encodeURIComponent(docUid)}/data-check`,
        {
          method: "POST",
          csrf: true,
          body: {},
        },
      );
      dataCheckResult = normalizeDataCheckResponse(raw, docUid);
    } catch (e) {
      errMsg = formatDocAiError(t, e);
    } finally {
      busyCheck = false;
    }
  }

  async function handleGeneratePreview(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (busyGenerate || !genTitle.trim()) return;
    busyGenerate = true;
    errMsg = null;
    try {
      const tableUid = genTableUid.trim();
      const res = await apiRequest<{ plan: { plan_uid: string } }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/docs/generate/preview`,
        {
          method: "POST",
          csrf: true,
          body: {
            title: genTitle.trim(),
            mode: tableUid ? "report_from_table" : "full_gen",
            criteria_text: genCriteria.trim() || undefined,
            table_uid: tableUid || undefined,
            amount_field_uid: genAmountFieldUid.trim() || undefined,
            prompt: genPrompt.trim() || undefined,
            source_refs: tableUid
              ? [{ resource_kind: "tbl_table", resource_uid: tableUid }]
              : [],
          },
        },
      );
      if (res.plan?.plan_uid) {
        onOpenPlan(res.plan.plan_uid);
      }
    } catch (e) {
      errMsg = formatDocAiError(t, e);
    } finally {
      busyGenerate = false;
    }
  }
</script>

<section class="nk-doc-ai-panel" data-testid="ai-doc-tools-panel">
  <div class="nk-row" style="justify-content: space-between;">
    <h2 style="margin: 0; font-size: 1.05rem;">
      {mode === "generate" ? t("ai.doc.generate_title") : t("ai.doc.tools_title")}
    </h2>
    <button
      type="button"
      class="nk-button"
      data-testid="ai-doc-tools-close"
      onclick={onClose}
    >
      {t("ai.doc.tools_close")}
    </button>
  </div>

  {#if errMsg}
    <p class="nk-alert-error" role="alert" data-testid="ai-doc-tools-error">{errMsg}</p>
  {/if}

  {#if mode === "generate"}
    <form class="nk-doc-ai-box" onsubmit={handleGeneratePreview} data-testid="ai-doc-generate-form">
      <div class="nk-doc-ai-grid">
        <div class="nk-field">
          <label for="nk-ai-doc-gen-title">{t("ai.doc.generate_doc_title")}</label>
          <input
            id="nk-ai-doc-gen-title"
            class="nk-input"
            type="text"
            data-testid="ai-doc-gen-title"
            bind:value={genTitle}
          />
        </div>
        <div class="nk-field">
          <label for="nk-ai-doc-gen-criteria">{t("ai.doc.generate_criteria")}</label>
          <input
            id="nk-ai-doc-gen-criteria"
            class="nk-input"
            type="text"
            data-testid="ai-doc-gen-criteria"
            bind:value={genCriteria}
          />
        </div>
        <div class="nk-field">
          <label for="nk-ai-doc-gen-table">{t("ai.doc.generate_table_uid")}</label>
          <input
            id="nk-ai-doc-gen-table"
            class="nk-input"
            type="text"
            data-testid="ai-doc-gen-table"
            bind:value={genTableUid}
          />
        </div>
        <div class="nk-field">
          <label for="nk-ai-doc-gen-amount">{t("ai.doc.generate_amount_field")}</label>
          <input
            id="nk-ai-doc-gen-amount"
            class="nk-input"
            type="text"
            data-testid="ai-doc-gen-amount-field"
            bind:value={genAmountFieldUid}
          />
        </div>
      </div>
      <div class="nk-field" style="margin-bottom: 0;">
        <label for="nk-ai-doc-gen-prompt">{t("ai.doc.generate_prompt")}</label>
        <textarea
          id="nk-ai-doc-gen-prompt"
          class="nk-input"
          rows="2"
          data-testid="ai-doc-gen-prompt"
          bind:value={genPrompt}
        ></textarea>
      </div>
      <div class="nk-row">
        <button
          type="submit"
          class="nk-button nk-button-primary"
          disabled={busyGenerate || !genTitle.trim()}
          data-testid="ai-doc-gen-submit-btn"
        >
          {busyGenerate ? t("ai.doc.generating") : t("ai.doc.generate_btn")}
        </button>
      </div>
    </form>
  {:else if docUid}
    <form class="nk-doc-ai-box" onsubmit={handleSelectionPreview} data-testid="ai-doc-selection-form">
      <h3 style="margin: 0; font-size: 0.95rem;">{t("ai.doc.selection_title")}</h3>
      <p class="nk-muted" style="margin: 0; font-size: 0.85rem;">{t("ai.doc.selection_note")}</p>

      <fieldset class="nk-doc-ai-fieldset">
        <legend>{t("ai.doc.select_blocks_label")}</legend>
        <div class="nk-doc-ai-blocks">
          {#each blocks as blk (blk.block_uid)}
            <label class="nk-doc-ai-block-item">
              <input
                type="checkbox"
                checked={selectedBlockUids.includes(blk.block_uid)}
                data-testid={`ai-doc-select-block-${blk.block_uid}`}
                onchange={() => toggleBlock(blk.block_uid)}
              />
              <span>
                <strong>[{blk.block_type}]</strong> {blockExcerpt(blk)}
              </span>
            </label>
          {/each}
        </div>
      </fieldset>

      <div class="nk-doc-ai-grid">
        <div class="nk-field">
          <label for="nk-ai-doc-op">{t("ai.doc.op_label")}</label>
          <select
            id="nk-ai-doc-op"
            class="nk-input"
            data-testid="ai-doc-op-select"
            bind:value={op}
          >
            {#each DOC_SELECTION_OPS as itemOp (itemOp)}
              <option value={itemOp}>{docSelectionOpLabel(t, itemOp)}</option>
            {/each}
          </select>
        </div>
        <div class="nk-field">
          <label for="nk-ai-doc-instr">{t("ai.doc.instruction_label")}</label>
          <input
            id="nk-ai-doc-instr"
            class="nk-input"
            type="text"
            placeholder={t("ai.doc.instruction_placeholder")}
            data-testid="ai-doc-instruction"
            bind:value={instruction}
          />
        </div>
      </div>

      <div class="nk-row">
        <button
          type="submit"
          class="nk-button nk-button-primary"
          disabled={busySelection || selectedBlockUids.length === 0}
          data-testid="ai-doc-selection-preview-btn"
        >
          {busySelection ? t("ai.doc.selection_previewing") : t("ai.doc.selection_preview_btn")}
        </button>
        <button
          type="button"
          class="nk-button"
          disabled={busyCheck}
          data-testid="ai-doc-datacheck-btn"
          onclick={() => void handleDataCheck()}
        >
          {busyCheck ? t("ai.doc.datachecking") : t("ai.doc.datacheck_btn")}
        </button>
      </div>
    </form>

    {#if dataCheckResult}
      <section
        class={dataCheckResult.is_consistent ? "nk-alert-success" : "nk-doc-ai-warn"}
        role="status"
        data-testid="ai-doc-datacheck-result"
      >
        <p style="margin: 0; font-weight: 600;">
          {dataCheckResult.is_consistent ? t("ai.doc.datacheck_ok") : t("ai.doc.datacheck_stale")}
        </p>
        {#if dataCheckResult.discrepancies.length > 0}
          <ul style="margin: 0.35rem 0 0 0; padding-left: 1.1rem; font-size: 0.85rem;">
            {#each dataCheckResult.discrepancies as d, idx (`${idx}:${d.detail}`)}
              <li>{d.detail}</li>
            {/each}
          </ul>
        {/if}
        {#if dataCheckResult.unconfirmed_inferences.length > 0}
          <div style="margin-top: 0.45rem;" data-testid="ai-doc-datacheck-inferences">
            <strong>{t("ai.doc.inferences_title")}:</strong>
            <ul style="margin: 0.25rem 0 0 0; padding-left: 1.1rem; font-size: 0.85rem;">
              {#each dataCheckResult.unconfirmed_inferences as inf, idx (`${idx}:${inf}`)}
                <li>
                  <span class="nk-doc-ai-inf-badge">{t("ai.doc.inference_badge")}</span>
                  {inf}
                </li>
              {/each}
            </ul>
          </div>
        {/if}
      </section>
    {/if}
  {/if}
</section>

<style>
  .nk-doc-ai-panel {
    margin: 0.75rem 0;
    padding: 0.75rem;
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: 6px;
    background: var(--nk-bg, #f8fafc);
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .nk-doc-ai-box {
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
  }

  .nk-doc-ai-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(12rem, 1fr));
    gap: 0.5rem;
  }

  .nk-doc-ai-grid .nk-field {
    margin-bottom: 0;
  }

  .nk-doc-ai-fieldset {
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: 6px;
    padding: 0.5rem 0.6rem;
    margin: 0;
    background: var(--nk-surface, #ffffff);
  }

  .nk-doc-ai-fieldset legend {
    font-weight: 600;
    font-size: 0.85rem;
  }

  .nk-doc-ai-blocks {
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }

  .nk-doc-ai-block-item {
    display: flex;
    align-items: flex-start;
    gap: 0.4rem;
    font-size: 0.84rem;
  }

  .nk-doc-ai-warn {
    padding: 0.65rem;
    border-radius: 6px;
    background: #fffbeb;
    color: #92400e;
    border: 1px solid #f59e0b;
  }

  .nk-doc-ai-inf-badge {
    display: inline-block;
    padding: 0.1rem 0.4rem;
    border-radius: 999px;
    background: #fffbeb;
    color: #92400e;
    border: 1px solid #f59e0b;
    font-size: 0.76rem;
    font-weight: 600;
    margin-right: 0.35rem;
  }
</style>

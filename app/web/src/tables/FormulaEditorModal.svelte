<!--
  T077: Formula Editor Modal — bilingual function catalog, clickable stable field
  reference picker, live & explicit AST/type/cycle validation with exact line:col
  diagnostics, fullscreen toggle with in-place return preserving unsaved draft,
  cursor & scroll position, and live zh-CN <-> en switching without clearing drafts.
  Zero hardcoded UI strings: every label resolves through `ft(...)`.
-->
<script lang="ts">
  import { onDestroy, tick } from "svelte";
  import { apiRequest, getCsrfToken, type ApiError } from "../api/client";
  import type { Locale } from "../i18n/index";
  import { formatDerivedValue, getDerivedError, isRedactedCell } from "./derivedFormat";
  import type {
    FieldDef,
    FormulaDefinition,
    FormulaErrorInfo,
    FormulaFunctionDoc,
    FormulaValidationResponse,
    Translator,
  } from "./types";

  let {
    open = false,
    ft,
    locale = "zh-CN",
    projectUid,
    tableUid,
    field = null,
    fields = [],
    onSaved,
    onClose,
  }: {
    open: boolean;
    ft: Translator;
    locale?: Locale;
    projectUid: string;
    tableUid: string;
    field: FieldDef | null;
    fields: FieldDef[];
    onSaved?: (formula: FormulaDefinition) => Promise<void> | void;
    onClose: () => void;
  } = $props();

  let expression = $state("");
  let isFullscreen = $state(false);
  let activeCategory = $state("all");
  let fnQuery = $state("");
  let selectedFnName = $state<string | null>(null);

  let catalog = $state<FormulaFunctionDoc[]>([]);
  let catalogLoading = $state(false);
  let catalogLoadedKey = $state("");

  let loadingFormula = $state(false);
  let loadedModalKey = $state("");
  let userEditedSinceOpen = $state(false);

  let validating = $state(false);
  let validation = $state<FormulaValidationResponse | null>(null);
  let validatedExpression = $state("");

  let saving = $state(false);
  let saveError = $state<string | null>(null);

  let textareaEl = $state<HTMLTextAreaElement | null>(null);
  let savedWindowScrollY = 0;

  let loadFormulaSeq = 0;
  let validateSeq = 0;
  let debounceHandle: ReturnType<typeof setTimeout> | null = null;

  const isZh = $derived(locale === "zh-CN");

  const referenceFields = $derived(
    fields.filter((f) => !field || f.field_uid !== field.field_uid),
  );

  const categoryIds = $derived.by(() => {
    const seen = new Set<string>(["all"]);
    const out: string[] = ["all"];
    for (const fn of catalog) {
      const cat = (fn.category || "").trim().toLowerCase();
      if (cat && !seen.has(cat)) {
        seen.add(cat);
        out.push(cat);
      }
    }
    return out;
  });

  const filteredCatalog = $derived.by(() => {
    const q = fnQuery.trim().toLowerCase();
    return catalog.filter((fn) => {
      const cat = (fn.category || "").trim().toLowerCase();
      if (activeCategory !== "all" && cat !== activeCategory) {
        return false;
      }
      if (!q) return true;
      return (
        fn.name.toLowerCase().includes(q) ||
        fn.signature.toLowerCase().includes(q) ||
        fn.summary_zh.toLowerCase().includes(q) ||
        fn.summary_en.toLowerCase().includes(q)
      );
    });
  });

  const selectedFn = $derived.by(() => {
    if (!selectedFnName) return null;
    return catalog.find((fn) => fn.name === selectedFnName) ?? null;
  });

  const hasCycle = $derived(
    Boolean(validation?.cycle_path_display && validation.cycle_path_display.trim().length > 0) ||
      (Array.isArray(validation?.cycle_path) && validation.cycle_path.length > 0),
  );

  const cyclePathText = $derived.by(() => {
    if (validation?.cycle_path_display && validation.cycle_path_display.trim().length > 0) {
      return validation.cycle_path_display;
    }
    if (Array.isArray(validation?.cycle_path) && validation.cycle_path.length > 0) {
      return validation.cycle_path.join(" -> ");
    }
    return "";
  });

  const errorMessageText = $derived.by(() => {
    const err = validation?.error;
    if (!err) return "";
    if (isZh) {
      return err.message_zh || err.message_en || err.code;
    }
    return err.message_en || err.message_zh || err.code;
  });

  const canSave = $derived(
    !saving &&
      !validating &&
      !loadingFormula &&
      Boolean(field) &&
      expression.trim().length > 0 &&
      validatedExpression === expression.trim() &&
      validation?.valid === true &&
      !hasCycle,
  );

  function clearDebounce(): void {
    if (debounceHandle !== null) {
      clearTimeout(debounceHandle);
      debounceHandle = null;
    }
  }

  onDestroy(() => {
    clearDebounce();
  });

  function categoryLabel(catId: string): string {
    const key = `tables.formula.cat.${catId}`;
    const label = ft(key);
    if (label !== key) return label;
    return catId;
  }

  function fnSummary(fn: FormulaFunctionDoc): string {
    return isZh ? fn.summary_zh || fn.summary_en : fn.summary_en || fn.summary_zh;
  }

  function formatPreview(val: unknown): string {
    return formatDerivedValue(val, ft);
  }

  function isSensitiveField(f: FieldDef): boolean {
    const raw = f.config?.sensitive_policy;
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) return false;
    return (raw as Record<string, unknown>)["enabled"] === true;
  }

  function fieldTypeLabel(fieldType: string): string {
    const key = `tables.type.${fieldType}`;
    const label = ft(key);
    return label === key ? fieldType : label;
  }

  async function loadCatalog(puid: string, tuid: string): Promise<void> {
    const key = `${puid}:${tuid}`;
    if (catalogLoadedKey === key && catalog.length > 0) return;
    catalogLoading = true;
    try {
      const res = await apiRequest<{ functions: FormulaFunctionDoc[] }>(
        `/api/v1/projects/${encodeURIComponent(puid)}/tables/${encodeURIComponent(tuid)}/formulas/catalog`,
      );
      catalog = Array.isArray(res.functions) ? res.functions : [];
      catalogLoadedKey = key;
    } catch {
      // Keep editor interactive even if catalog load fails transiently
    } finally {
      catalogLoading = false;
    }
  }

  async function loadSavedFormula(puid: string, tuid: string, fuid: string): Promise<void> {
    const seq = ++loadFormulaSeq;
    loadingFormula = true;
    try {
      const res = await apiRequest<{ formula: FormulaDefinition | null }>(
        `/api/v1/projects/${encodeURIComponent(puid)}/tables/${encodeURIComponent(tuid)}/fields/${encodeURIComponent(fuid)}/formula`,
      );
      if (seq !== loadFormulaSeq || userEditedSinceOpen) return;
      const saved = res?.formula ?? null;
      const initial = saved?.display_expression || saved?.canonical_expression || "";
      expression = initial;
      if (initial.trim().length > 0) {
        void runValidation(initial.trim(), ++validateSeq);
      } else {
        validation = null;
        validatedExpression = "";
      }
    } catch {
      if (seq !== loadFormulaSeq || userEditedSinceOpen) return;
      expression = "";
      validation = null;
      validatedExpression = "";
    } finally {
      if (seq === loadFormulaSeq) {
        loadingFormula = false;
      }
    }
  }

  // Only sync/load when modal opens or switches to a different field — NEVER on locale changes!
  $effect(() => {
    const isOpen = open;
    const puid = projectUid;
    const tuid = tableUid;
    const fuid = field?.field_uid ?? "";

    if (!isOpen || !fuid) {
      if (loadedModalKey !== "") {
        clearDebounce();
        loadedModalKey = "";
        isFullscreen = false;
      }
      return;
    }

    const nextKey = `${puid}:${tuid}:${fuid}`;
    if (nextKey === loadedModalKey) {
      return;
    }

    loadedModalKey = nextKey;
    clearDebounce();
    userEditedSinceOpen = false;
    expression = "";
    validation = null;
    validatedExpression = "";
    saveError = null;
    activeCategory = "all";
    fnQuery = "";
    selectedFnName = null;

    void loadCatalog(puid, tuid);
    void loadSavedFormula(puid, tuid, fuid);
  });

  function scheduleValidation(expr: string): void {
    clearDebounce();
    const trimmed = expr.trim();
    if (!trimmed) {
      validateSeq += 1;
      validation = null;
      validatedExpression = "";
      validating = false;
      return;
    }
    validating = true;
    const seq = ++validateSeq;
    debounceHandle = setTimeout(() => {
      debounceHandle = null;
      void runValidation(trimmed, seq);
    }, 220);
  }

  function handleValidateClick(): void {
    clearDebounce();
    const trimmed = expression.trim();
    if (!trimmed) {
      validation = null;
      validatedExpression = "";
      validating = false;
      return;
    }
    validating = true;
    const seq = ++validateSeq;
    void runValidation(trimmed, seq);
  }

  async function runValidation(expr: string, seq: number): Promise<void> {
    if (!field) return;
    try {
      const body: { expression: string; field_uid?: string } = {
        expression: expr,
        field_uid: field.field_uid,
      };
      const res = await apiRequest<FormulaValidationResponse>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/formulas/validate`,
        {
          method: "POST",
          csrf: true,
          body,
        },
      );
      if (seq === validateSeq) {
        validation = res;
        validatedExpression = expr;
      }
    } catch (e) {
      if (seq === validateSeq) {
        const apiErr = e as ApiError;
        validation = {
          valid: false,
          error: {
            code: apiErr?.code || "VALIDATION_ERROR",
            line: 1,
            col: 1,
            message_zh: apiErr?.message || ft("tables.formula.validate_failed"),
            message_en: apiErr?.message || ft("tables.formula.validate_failed"),
          },
        };
        validatedExpression = expr;
      }
    } finally {
      if (seq === validateSeq) {
        validating = false;
      }
    }
  }

  function handleExpressionInput(ev: Event): void {
    const el = ev.currentTarget as HTMLTextAreaElement;
    userEditedSinceOpen = true;
    saveError = null;
    expression = el.value;
    scheduleValidation(el.value);
  }

  function insertAtCursor(snippet: string, caretOffsetFromEnd = 0): void {
    userEditedSinceOpen = true;
    saveError = null;
    const el = textareaEl;
    if (!el) {
      expression = expression + snippet;
      scheduleValidation(expression);
      return;
    }
    const start = el.selectionStart ?? expression.length;
    const end = el.selectionEnd ?? expression.length;
    const next = expression.slice(0, start) + snippet + expression.slice(end);
    expression = next;
    scheduleValidation(next);
    const caret = Math.max(0, start + snippet.length - caretOffsetFromEnd);
    void tick().then(() => {
      if (!textareaEl) return;
      textareaEl.focus();
      textareaEl.setSelectionRange(caret, caret);
    });
  }

  function handleInsertField(f: FieldDef): void {
    insertAtCursor(`{${f.name}}`);
  }

  function handleInsertFunction(fn: FormulaFunctionDoc): void {
    selectedFnName = fn.name;
    insertAtCursor(`${fn.name}()`, 1);
  }

  function handleSelectFunction(fn: FormulaFunctionDoc): void {
    selectedFnName = fn.name;
  }

  function handleSelectCategory(catId: string): void {
    activeCategory = catId;
  }

  function toggleFullscreen(): void {
    const selStart = textareaEl?.selectionStart ?? null;
    const selEnd = textareaEl?.selectionEnd ?? null;
    const taScrollTop = textareaEl?.scrollTop ?? 0;

    if (!isFullscreen) {
      savedWindowScrollY = window.scrollY;
      isFullscreen = true;
      void tick().then(() => {
        if (textareaEl) {
          textareaEl.scrollTop = taScrollTop;
          if (selStart !== null && selEnd !== null) {
            textareaEl.focus();
            textareaEl.setSelectionRange(selStart, selEnd);
          }
        }
      });
    } else {
      isFullscreen = false;
      void tick().then(() => {
        window.scrollTo(0, savedWindowScrollY);
        if (textareaEl) {
          textareaEl.scrollTop = taScrollTop;
          if (selStart !== null && selEnd !== null) {
            textareaEl.focus();
            textareaEl.setSelectionRange(selStart, selEnd);
          }
        }
      });
    }
  }

  function handleKeydown(ev: KeyboardEvent): void {
    if (ev.key === "Escape") {
      ev.preventDefault();
      if (isFullscreen) {
        toggleFullscreen();
      } else {
        onClose();
      }
    }
  }

  async function handleSave(): Promise<void> {
    if (!canSave || !field) return;
    saving = true;
    saveError = null;
    const expr = expression.trim();
    try {
      const headers: Record<string, string> = {
        "Content-Type": "application/json",
      };
      const csrf = getCsrfToken();
      if (csrf) {
        headers["X-CSRF-Token"] = csrf;
      }
      const resp = await fetch(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/fields/${encodeURIComponent(field.field_uid)}/formula`,
        {
          method: "PUT",
          headers,
          credentials: "same-origin",
          body: JSON.stringify({ expression: expr }),
        },
      );
      const rawText = await resp.text();
      let payload: Record<string, unknown> | null = null;
      try {
        payload = rawText ? (JSON.parse(rawText) as Record<string, unknown>) : null;
      } catch {
        payload = null;
      }

      if (!resp.ok) {
        if (resp.status === 422 && payload) {
          const errInfo = (payload["error"] ?? null) as FormulaErrorInfo | null;
          const cycPath = Array.isArray(payload["cycle_path"])
            ? (payload["cycle_path"] as string[])
            : null;
          const cycDisplay =
            typeof payload["cycle_path_display"] === "string"
              ? (payload["cycle_path_display"] as string)
              : null;
          if (errInfo || cycDisplay || (cycPath && cycPath.length > 0)) {
            validation = {
              valid: false,
              error: errInfo,
              cycle_path: cycPath,
              cycle_path_display: cycDisplay,
            };
            validatedExpression = expr;
            return;
          }
        }
        const msgId = typeof payload?.["message_id"] === "string" ? payload["message_id"] : "";
        const translated = msgId ? ft(msgId) : "";
        if (translated && translated !== msgId) {
          saveError = translated;
        } else if (typeof payload?.["message"] === "string" && payload["message"].trim() !== "") {
          saveError = payload["message"];
        } else {
          saveError = ft("tables.formula.save_failed");
        }
        return;
      }

      const savedFormula = (payload?.["formula"] ?? null) as FormulaDefinition | null;
      isFullscreen = false;
      if (savedFormula && onSaved) {
        await onSaved(savedFormula);
      }
      onClose();
    } catch {
      saveError = ft("tables.formula.save_failed");
    } finally {
      saving = false;
    }
  }
</script>

{#if open && field}
  <div
    class="nk-formula-modal"
    class:is-fullscreen={isFullscreen}
    role="dialog"
    aria-modal={isFullscreen ? "true" : undefined}
    aria-label={ft("tables.formula.editor_title")}
    tabindex="-1"
    data-testid="formula-editor-modal"
    data-fullscreen={isFullscreen ? "true" : "false"}
    onkeydown={handleKeydown}
  >
    <header class="nk-formula-header">
      <div class="nk-formula-title-group">
        <h3 class="nk-formula-title" data-testid="formula-editor-title">
          {ft("tables.formula.editor_title")}
        </h3>
        <span class="nk-formula-field-badge" data-testid="formula-editing-field">
          {ft("tables.formula.editing_field", { name: field.name })}
        </span>
      </div>
      <div class="nk-formula-header-actions">
        <button
          type="button"
          class="nk-button"
          aria-pressed={isFullscreen}
          data-testid="formula-fullscreen-btn"
          onclick={toggleFullscreen}
        >
          {isFullscreen
            ? ft("tables.formula.fullscreen_exit")
            : ft("tables.formula.fullscreen_enter")}
        </button>
        <button
          type="button"
          class="nk-button"
          data-testid="formula-close-btn"
          onclick={onClose}
        >
          {ft("tables.formula.close_btn")}
        </button>
      </div>
    </header>

    <div class="nk-formula-body">
      <section class="nk-formula-main">
        <div class="nk-formula-field-row">
          <div class="nk-formula-label-bar">
            <label for="nk-formula-expression-input" class="nk-formula-label">
              {ft("tables.formula.expression_label")}
            </label>
            <button
              type="button"
              class="nk-button"
              disabled={validating || loadingFormula || !expression.trim()}
              data-testid="formula-validate-btn"
              onclick={handleValidateClick}
            >
              {ft("tables.formula.validate_btn")}
            </button>
          </div>
          <textarea
            id="nk-formula-expression-input"
            class="nk-formula-textarea"
            bind:this={textareaEl}
            value={expression}
            oninput={handleExpressionInput}
            placeholder={ft("tables.formula.expression_placeholder")}
            rows={isFullscreen ? 10 : 5}
            spellcheck="false"
            data-testid="formula-expression-input"
          ></textarea>
        </div>

        <div class="nk-formula-validation" aria-live="polite">
          {#if loadingFormula}
            <p class="nk-muted" data-testid="formula-loading-status">
              {ft("tables.formula.loading")}
            </p>
          {:else if validating}
            <p class="nk-muted" data-testid="formula-validating-status">
              {ft("tables.formula.validating")}
            </p>
          {:else if hasCycle}
            <div
              class="nk-formula-banner-error"
              role="alert"
              data-testid="formula-cycle-banner"
              data-cycle-path={cyclePathText}
            >
              <strong>{ft("tables.formula.cycle_heading")}</strong>
              <div class="nk-formula-cycle-row">
                <span>{ft("tables.formula.cycle_path_label")}:</span>
                <code class="nk-formula-cycle-code" data-testid="formula-cycle-path">
                  {cyclePathText}
                </code>
              </div>
              {#if errorMessageText}
                <p class="nk-formula-err-msg">{errorMessageText}</p>
              {/if}
            </div>
          {:else if validation && !validation.valid}
            <div
              class="nk-formula-banner-error"
              role="alert"
              data-testid="formula-error-banner"
              data-error-code={validation.error?.code ?? ""}
              data-error-line={validation.error?.line ?? ""}
              data-error-col={validation.error?.col ?? ""}
            >
              <strong>{ft("tables.formula.invalid_badge")}</strong>
              {#if errorMessageText}
                <p class="nk-formula-err-msg" data-testid="formula-error-message">
                  {errorMessageText}
                </p>
              {/if}
              {#if validation.error && typeof validation.error.line === "number" && typeof validation.error.col === "number"}
                <span class="nk-formula-pos-pill" data-testid="formula-error-position">
                  {ft("tables.formula.error_position", {
                    line: validation.error.line,
                    col: validation.error.col,
                  })}
                </span>
              {/if}
            </div>
          {:else if validation?.valid}
            <div class="nk-formula-banner-ok" data-testid="formula-valid-banner">
              <div class="nk-formula-ok-row">
                <span class="nk-formula-pill-ok">{ft("tables.formula.valid_badge")}</span>
                {#if validation.inferred_type}
                  <span class="nk-formula-pill-meta" data-testid="formula-inferred-type">
                    {ft("tables.formula.return_type")}: <code>{validation.inferred_type}</code>
                  </span>
                {/if}
                {#if validation.preview !== undefined && validation.preview !== null}
                  {@const previewRedacted = isRedactedCell(validation.preview)}
                  {@const previewErr = getDerivedError(validation.preview)}
                  <span
                    class="nk-formula-pill-meta"
                    data-testid="formula-preview-value"
                    data-redacted={previewRedacted ? "true" : undefined}
                    data-derived-error={previewErr ? previewErr.code : undefined}
                  >
                    {ft("tables.formula.preview_label")}: <code>{formatPreview(validation.preview)}</code>
                  </span>
                {/if}
              </div>
              {#if validation.display_expression}
                <div class="nk-formula-display-row" data-testid="formula-display-expr">
                  <span>{ft("tables.formula.display_expr_label")}:</span>
                  <code>{validation.display_expression}</code>
                </div>
              {/if}
            </div>
          {/if}

          {#if saveError}
            <div
              class="nk-formula-banner-error"
              role="alert"
              data-testid="formula-save-error"
            >
              {saveError}
            </div>
          {/if}
        </div>

        <div class="nk-formula-picker" data-testid="formula-field-picker">
          <h4 class="nk-formula-subheading">{ft("tables.formula.fields_heading")}</h4>
          {#if referenceFields.length === 0}
            <p class="nk-muted">{ft("tables.formula.fields_empty")}</p>
          {:else}
            <div class="nk-formula-field-chips">
              {#each referenceFields as f (f.field_uid)}
                <button
                  type="button"
                  class="nk-formula-field-chip"
                  data-testid={`formula-field-chip-${f.field_uid}`}
                  onclick={() => handleInsertField(f)}
                >
                  <span>{f.name}</span>
                  <small class="nk-formula-chip-type">{fieldTypeLabel(f.field_type)}</small>
                  {#if isSensitiveField(f)}
                    <span class="nk-formula-sens-badge">{ft("tables.sensitive.badge")}</span>
                  {/if}
                </button>
              {/each}
            </div>
          {/if}
        </div>
      </section>

      <aside class="nk-formula-catalog" data-testid="formula-catalog-panel">
        <h4 class="nk-formula-subheading">{ft("tables.formula.catalog_heading")}</h4>
        <input
          type="search"
          class="nk-input"
          bind:value={fnQuery}
          placeholder={ft("tables.formula.catalog_search_placeholder")}
          aria-label={ft("tables.formula.catalog_search_label")}
          data-testid="formula-catalog-search"
        />
        <div
          class="nk-formula-cat-tabs"
          role="group"
          aria-label={ft("tables.formula.catalog_tabs_label")}
        >
          {#each categoryIds as catId (catId)}
            <button
              type="button"
              class="nk-formula-cat-btn"
              class:is-active={activeCategory === catId}
              aria-pressed={activeCategory === catId}
              data-testid={`formula-cat-${catId}`}
              onclick={() => handleSelectCategory(catId)}
            >
              {categoryLabel(catId)}
            </button>
          {/each}
        </div>

        {#if catalogLoading && catalog.length === 0}
          <p class="nk-muted">{ft("tables.formula.catalog_loading")}</p>
        {:else if filteredCatalog.length === 0}
          <p class="nk-muted" data-testid="formula-catalog-empty">
            {ft("tables.formula.catalog_empty")}
          </p>
        {:else}
          <ul class="nk-formula-fn-list" data-testid="formula-catalog-list">
            {#each filteredCatalog as fn (fn.name)}
              <li
                class="nk-formula-fn-card"
                class:is-selected={selectedFnName === fn.name}
                data-testid={`formula-fn-item-${fn.name}`}
              >
                <div class="nk-formula-fn-top">
                  <button
                    type="button"
                    class="nk-formula-fn-select-btn"
                    onclick={() => handleSelectFunction(fn)}
                  >
                    <code class="nk-formula-fn-name">{fn.name}</code>
                  </button>
                  <button
                    type="button"
                    class="nk-formula-btn-inline"
                    data-testid={`formula-fn-insert-${fn.name}`}
                    onclick={() => handleInsertFunction(fn)}
                  >
                    {ft("tables.formula.insert_btn")}
                  </button>
                </div>
                <p class="nk-formula-fn-desc" data-testid={`formula-fn-summary-${fn.name}`}>
                  {fnSummary(fn)}
                </p>
              </li>
            {/each}
          </ul>
        {/if}

        {#if selectedFn}
          <div class="nk-formula-fn-detail" data-testid="formula-fn-detail">
            <div class="nk-formula-detail-row">
              <span>{ft("tables.formula.signature_label")}:</span>
              <code class="nk-formula-fn-sig">{selectedFn.signature}</code>
            </div>
            <p class="nk-formula-detail-desc">{fnSummary(selectedFn)}</p>
            {#if selectedFn.example}
              <div class="nk-formula-fn-example">
                <span>{ft("tables.formula.example_label")}:</span>
                <code>{selectedFn.example}</code>
              </div>
            {/if}
          </div>
        {/if}
      </aside>
    </div>

    <footer class="nk-formula-footer">
      <button
        type="button"
        class="nk-button"
        data-testid="formula-cancel-btn"
        onclick={onClose}
      >
        {ft("tables.formula.cancel_btn")}
      </button>
      <button
        type="button"
        class="nk-button nk-button-primary"
        disabled={!canSave}
        data-testid="formula-save-btn"
        onclick={handleSave}
      >
        {saving ? ft("tables.formula.saving_btn") : ft("tables.formula.save_btn")}
      </button>
    </footer>
  </div>
{/if}

<style>
  .nk-formula-modal {
    width: 100%;
    background: var(--nk-surface, #ffffff);
    color: var(--nk-text, #0f172a);
    border: 2px solid var(--nk-accent, #1d4ed8);
    border-radius: var(--nk-radius, 8px);
    display: flex;
    flex-direction: column;
    overflow: hidden;
    margin-bottom: var(--nk-space-md, 1rem);
    box-shadow: 0 10px 24px rgba(15, 23, 42, 0.12);
  }

  .nk-formula-modal.is-fullscreen {
    position: fixed;
    inset: 0;
    z-index: 900;
    width: 100vw;
    height: 100vh;
    max-height: 100vh;
    margin: 0;
    border: none;
    border-radius: 0;
    box-shadow: none;
  }

  .nk-formula-header,
  .nk-formula-footer {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--nk-space-sm, 0.5rem);
    padding: var(--nk-space-md, 1rem);
    border-bottom: 1px solid var(--nk-border, #cbd5e1);
    background: var(--nk-surface-subtle, #f1f5f9);
  }

  .nk-formula-footer {
    border-bottom: none;
    border-top: 1px solid var(--nk-border, #cbd5e1);
    justify-content: flex-end;
  }

  .nk-formula-title-group {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--nk-space-sm, 0.5rem);
  }

  .nk-formula-title {
    margin: 0;
    font-size: 1.05rem;
    color: var(--nk-text, #0f172a);
  }

  .nk-formula-field-badge {
    display: inline-block;
    padding: 0.15rem 0.5rem;
    border-radius: 999px;
    font-size: 0.82rem;
    background: var(--nk-surface, #ffffff);
    color: var(--nk-text, #0f172a);
    border: 1px solid var(--nk-border, #cbd5e1);
  }

  .nk-formula-header-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--nk-space-xs, 0.25rem);
  }

  .nk-formula-body {
    display: grid;
    grid-template-columns: 1.35fr 1fr;
    gap: var(--nk-space-md, 1rem);
    padding: var(--nk-space-md, 1rem);
    overflow: auto;
    flex: 1;
    min-height: 0;
  }

  @media (max-width: 820px) {
    .nk-formula-body {
      grid-template-columns: 1fr;
    }
    .nk-formula-catalog {
      border-left: none;
      border-top: 1px solid var(--nk-border, #cbd5e1);
      padding-left: 0;
      padding-top: var(--nk-space-md, 1rem);
    }
  }

  .nk-formula-main {
    display: flex;
    flex-direction: column;
    gap: var(--nk-space-md, 1rem);
    min-width: 0;
  }

  .nk-formula-field-row {
    display: flex;
    flex-direction: column;
    gap: var(--nk-space-xs, 0.25rem);
  }

  .nk-formula-label-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--nk-space-sm, 0.5rem);
  }

  .nk-formula-label {
    font-weight: 600;
    font-size: 0.92rem;
    color: var(--nk-text, #0f172a);
  }

  .nk-formula-textarea {
    width: 100%;
    padding: 0.6rem 0.75rem;
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: var(--nk-radius, 8px);
    font-family: var(--nk-font-mono, monospace);
    font-size: 0.92rem;
    line-height: 1.5;
    color: var(--nk-text, #0f172a);
    background: var(--nk-surface, #ffffff);
    resize: vertical;
  }

  .nk-formula-validation {
    min-height: 1.5rem;
  }

  .nk-formula-banner-error {
    background: var(--nk-danger-bg, #fef2f2);
    color: var(--nk-danger, #b91c1c);
    border: 1px solid var(--nk-danger, #b91c1c);
    border-radius: var(--nk-radius, 8px);
    padding: var(--nk-space-sm, 0.5rem) 0.75rem;
    font-size: 0.88rem;
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
  }

  .nk-formula-err-msg {
    margin: 0;
  }

  .nk-formula-cycle-row {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
    align-items: baseline;
  }

  .nk-formula-cycle-code {
    font-family: var(--nk-font-mono, monospace);
    font-weight: 600;
    word-break: break-word;
  }

  .nk-formula-banner-ok {
    background: var(--nk-success-bg, #f0fdf4);
    color: var(--nk-success, #166534);
    border: 1px solid var(--nk-success, #166534);
    border-radius: var(--nk-radius, 8px);
    padding: var(--nk-space-sm, 0.5rem) 0.75rem;
    font-size: 0.88rem;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }

  .nk-formula-ok-row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--nk-space-sm, 0.5rem);
    align-items: center;
  }

  .nk-formula-display-row {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
    align-items: baseline;
    font-size: 0.84rem;
  }

  .nk-formula-pill-ok,
  .nk-formula-pill-meta,
  .nk-formula-pos-pill,
  .nk-formula-sens-badge {
    display: inline-block;
    width: fit-content;
    padding: 0.15rem 0.5rem;
    border-radius: 999px;
    font-size: 0.78rem;
    background: var(--nk-surface, #ffffff);
    color: var(--nk-text, #0f172a);
    border: 1px solid var(--nk-border, #cbd5e1);
  }

  .nk-formula-pos-pill {
    color: var(--nk-danger, #b91c1c);
    border-color: var(--nk-danger, #b91c1c);
    font-family: var(--nk-font-mono, monospace);
  }

  .nk-formula-sens-badge {
    color: var(--nk-danger, #b91c1c);
    border-color: var(--nk-danger, #b91c1c);
  }

  .nk-formula-subheading {
    margin: 0 0 var(--nk-space-xs, 0.25rem);
    font-size: 0.92rem;
    color: var(--nk-text, #0f172a);
  }

  .nk-formula-field-chips {
    display: flex;
    flex-wrap: wrap;
    gap: var(--nk-space-xs, 0.25rem);
  }

  .nk-formula-field-chip {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    padding: 0.3rem 0.55rem;
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: var(--nk-radius, 8px);
    background: var(--nk-surface-subtle, #f1f5f9);
    color: var(--nk-text, #0f172a);
    cursor: pointer;
    font-size: 0.84rem;
    font-family: inherit;
  }

  .nk-formula-chip-type {
    color: var(--nk-text-muted, #475569);
    font-size: 0.76rem;
  }

  .nk-formula-catalog {
    display: flex;
    flex-direction: column;
    gap: var(--nk-space-sm, 0.5rem);
    border-left: 1px solid var(--nk-border, #cbd5e1);
    padding-left: var(--nk-space-md, 1rem);
    min-height: 0;
    min-width: 0;
  }

  .nk-formula-cat-tabs {
    display: flex;
    flex-wrap: wrap;
    gap: 0.25rem;
  }

  .nk-formula-cat-btn {
    padding: 0.2rem 0.55rem;
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: 999px;
    background: var(--nk-surface, #ffffff);
    color: var(--nk-text, #0f172a);
    font-size: 0.78rem;
    font-family: inherit;
    cursor: pointer;
  }

  .nk-formula-cat-btn.is-active {
    background: var(--nk-accent, #1d4ed8);
    color: var(--nk-accent-text, #ffffff);
    border-color: var(--nk-accent, #1d4ed8);
  }

  .nk-formula-fn-list {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow: auto;
    max-height: 16rem;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }

  .nk-formula-modal.is-fullscreen .nk-formula-fn-list {
    max-height: none;
    flex: 1;
  }

  .nk-formula-fn-card {
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: var(--nk-radius, 8px);
    padding: 0.45rem 0.55rem;
    background: var(--nk-surface, #ffffff);
  }

  .nk-formula-fn-card.is-selected {
    border-color: var(--nk-accent, #1d4ed8);
    background: var(--nk-surface-subtle, #f1f5f9);
  }

  .nk-formula-fn-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.35rem;
  }

  .nk-formula-fn-select-btn {
    background: transparent;
    border: none;
    padding: 0;
    margin: 0;
    cursor: pointer;
    text-align: left;
    color: var(--nk-text, #0f172a);
    font: inherit;
  }

  .nk-formula-fn-name,
  .nk-formula-fn-sig {
    font-family: var(--nk-font-mono, monospace);
    font-weight: 600;
    font-size: 0.84rem;
    color: var(--nk-text, #0f172a);
  }

  .nk-formula-fn-desc {
    margin: 0.25rem 0 0;
    font-size: 0.8rem;
    color: var(--nk-text-muted, #475569);
  }

  .nk-formula-btn-inline {
    padding: 0.15rem 0.5rem;
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: var(--nk-radius, 8px);
    background: var(--nk-surface, #ffffff);
    color: var(--nk-text, #0f172a);
    font-size: 0.78rem;
    font-family: inherit;
    cursor: pointer;
  }

  .nk-formula-fn-detail {
    border-top: 1px solid var(--nk-border, #cbd5e1);
    padding-top: var(--nk-space-sm, 0.5rem);
    font-size: 0.84rem;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }

  .nk-formula-detail-row {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
    align-items: baseline;
  }

  .nk-formula-detail-desc {
    margin: 0;
    color: var(--nk-text-muted, #475569);
  }

  .nk-formula-fn-example {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
    align-items: center;
    background: var(--nk-surface-subtle, #f1f5f9);
    color: var(--nk-text, #0f172a);
    padding: 0.35rem 0.5rem;
    border-radius: var(--nk-radius, 8px);
  }

  .nk-button:disabled {
    opacity: 0.55;
    cursor: not-allowed;
  }
</style>

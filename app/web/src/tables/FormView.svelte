<!--
  T074b: In-Project Form View — required/type validation, default values,
  idempotency key deduplication preventing duplicate record creation on double submit,
  and submission receipt with deep-link navigation to the created record.
  Zero hardcoded UI strings: every label resolves through `ft(...)`.
-->
<script lang="ts">
  import { apiRequest, type ApiError } from "../api/client";
  import { spotlight } from "../ui/liquidGlass";
  import type {
    FieldDef,
    FormFieldDescriptor,
    FormSubmissionReceipt,
    FormViewSchemaPayload,
    Translator,
  } from "./types";

  interface SelectOption {
    id: string;
    label: string;
  }

  let {
    ft,
    projectUid,
    tableUid,
    viewUid,
    fields = [],
    onOpenRecordDetail,
    onSubmitted,
  }: {
    ft: Translator;
    projectUid: string;
    tableUid: string;
    viewUid: string;
    fields?: FieldDef[];
    onOpenRecordDetail: (recordUid: string) => void;
    onSubmitted?: (receipt: FormSubmissionReceipt) => void | Promise<void>;
  } = $props();

  let schema = $state<FormViewSchemaPayload | null>(null);
  let values = $state<Record<string, string>>({});
  let idempotencyKey = $state(generateIdempotencyKey());
  let loading = $state(false);
  let submitting = $state(false);
  let errorMsg = $state<string | null>(null);
  let receipt = $state<FormSubmissionReceipt | null>(null);

  let requestSeq = 0;
  let lastSessionKey = "";

  const fallbackFieldByUid = $derived(
    Object.fromEntries(fields.map((f) => [f.field_uid, f])) as Record<string, FieldDef>,
  );

  function generateIdempotencyKey(): string {
    if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
      return `form_${crypto.randomUUID()}`;
    }
    return `form_${Date.now()}_${Math.random().toString(16).slice(2)}`;
  }

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      return ft((err as ApiError).message_id);
    }
    return ft("system.error.internal");
  }

  function unwrapFormSchema(
    raw: FormViewSchemaPayload | { form?: FormViewSchemaPayload },
  ): FormViewSchemaPayload {
    if (raw && typeof raw === "object" && "form" in raw && raw.form) {
      return raw.form;
    }
    return raw as FormViewSchemaPayload;
  }

  function unwrapReceipt(
    raw: FormSubmissionReceipt | { receipt?: FormSubmissionReceipt },
  ): FormSubmissionReceipt {
    if (raw && typeof raw === "object" && "receipt" in raw && raw.receipt) {
      return raw.receipt;
    }
    return raw as FormSubmissionReceipt;
  }

  function getSelectOptions(field: FormFieldDescriptor): SelectOption[] {
    const raw =
      field.config?.options ?? fallbackFieldByUid[field.field_uid]?.config?.options;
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

  function inputTypeForField(fieldType: string): string {
    if (fieldType === "date") return "date";
    if (fieldType === "email") return "email";
    if (fieldType === "url") return "url";
    return "text";
  }

  function hydrateDefaults(payload: FormViewSchemaPayload): void {
    const next: Record<string, string> = {};
    for (const f of payload.fields) {
      if (f.field_type === "checkbox") {
        next[f.field_uid] =
          f.default_value === true || f.default_value === "true" ? "true" : "false";
      } else if (f.default_value !== null && f.default_value !== undefined) {
        next[f.field_uid] =
          typeof f.default_value === "object"
            ? JSON.stringify(f.default_value)
            : String(f.default_value);
      } else {
        next[f.field_uid] = "";
      }
    }
    values = next;
  }

  async function loadFormSchema(): Promise<void> {
    const seq = ++requestSeq;
    loading = true;
    errorMsg = null;
    try {
      const raw = await apiRequest<FormViewSchemaPayload | { form?: FormViewSchemaPayload }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/views/${encodeURIComponent(viewUid)}/form`,
      );
      if (seq !== requestSeq) return;
      const payload = unwrapFormSchema(raw);
      schema = payload;
      hydrateDefaults(payload);
    } catch (err) {
      if (seq !== requestSeq) return;
      schema = null;
      errorMsg = formatErr(err);
    } finally {
      if (seq === requestSeq) {
        loading = false;
      }
    }
  }

  $effect(() => {
    const sessionKey = `${projectUid}|${tableUid}|${viewUid}`;
    if (sessionKey === lastSessionKey) return;
    lastSessionKey = sessionKey;
    receipt = null;
    errorMsg = null;
    idempotencyKey = generateIdempotencyKey();
    void loadFormSchema();
  });

  function handleFieldInput(fieldUid: string, ev: Event): void {
    const nextVal = (ev.currentTarget as HTMLInputElement | HTMLSelectElement).value;
    values = { ...values, [fieldUid]: nextVal };
  }

  function handleCheckboxChange(fieldUid: string, ev: Event): void {
    const checked = (ev.currentTarget as HTMLInputElement).checked;
    values = { ...values, [fieldUid]: checked ? "true" : "false" };
  }

  async function submitForm(): Promise<void> {
    if (!schema || !schema.can_submit || submitting) return;
    errorMsg = null;

    // Client-side required validation before network call (preserves idempotencyKey)
    for (const f of schema.fields) {
      const raw = (values[f.field_uid] ?? "").trim();
      if (f.is_required) {
        if (f.field_type === "checkbox") {
          if (raw !== "true") {
            errorMsg = ft("tables.form.required_missing", { field: f.name });
            return;
          }
        } else if (!raw) {
          errorMsg = ft("tables.form.required_missing", { field: f.name });
          return;
        }
      }
    }

    const payloadValues: Record<string, unknown> = {};
    for (const f of schema.fields) {
      const raw = (values[f.field_uid] ?? "").trim();
      if (f.field_type === "checkbox") {
        payloadValues[f.field_uid] = raw === "true";
        continue;
      }
      if (!raw) continue;
      if (f.field_type === "integer") {
        const parsed = Number.parseInt(raw, 10);
        payloadValues[f.field_uid] = Number.isNaN(parsed) ? raw : parsed;
      } else if (f.field_type === "decimal" || f.field_type === "percent") {
        const parsed = Number.parseFloat(raw);
        payloadValues[f.field_uid] = Number.isNaN(parsed) ? raw : parsed;
      } else {
        payloadValues[f.field_uid] = raw;
      }
    }

    submitting = true;
    try {
      const raw = await apiRequest<FormSubmissionReceipt | { receipt?: FormSubmissionReceipt }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/views/${encodeURIComponent(viewUid)}/form/submit`,
        {
          method: "POST",
          csrf: true,
          body: {
            idempotency_key: idempotencyKey,
            values: payloadValues,
          },
        },
      );
      const submittedReceipt = unwrapReceipt(raw);
      receipt = submittedReceipt;
      await onSubmitted?.(submittedReceipt);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      submitting = false;
    }
  }

  function handleFormSubmit(ev: SubmitEvent): void {
    ev.preventDefault();
    void submitForm();
  }

  function handleOpenCreatedRecord(): void {
    if (!receipt) return;
    onOpenRecordDetail(receipt.record_uid);
  }

  function resetForAnother(): void {
    receipt = null;
    errorMsg = null;
    idempotencyKey = generateIdempotencyKey();
    if (schema) hydrateDefaults(schema);
  }
</script>

<section
  class="nk-form-wrap nk-spotlight"
  use:spotlight
  aria-label={ft("tables.view.form")}
  data-testid="table-form-view"
>
  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="form-error">{errorMsg}</div>
  {/if}

  {#if loading}
    <p class="nk-muted">{ft("tables.detail.loading")}</p>
  {:else if receipt}
    <div class="nk-form-receipt" data-testid="form-receipt">
      <h4 class="nk-form-heading">{ft("tables.form.receipt_heading")}</h4>
      {#if schema?.submit_receipt_message}
        <p class="nk-form-receipt-message" data-testid="form-receipt-message">
          {schema.submit_receipt_message}
        </p>
      {/if}
      <p class="nk-form-receipt-line">
        <span>{ft("tables.form.receipt_code", { code: "" })}</span>
        <code class="nk-form-code" data-testid="form-receipt-code">{receipt.receipt_code}</code>
      </p>
      <p class="nk-muted nk-form-receipt-line">
        <span>{ft("tables.form.receipt_record", { recordUid: "" })}</span>
        <code class="nk-form-code" data-testid="form-receipt-record-uid">{receipt.record_uid}</code>
      </p>
      {#if receipt.deduplicated}
        <p class="nk-muted" data-testid="form-deduplicated-notice">
          {ft("tables.form.deduplicated_notice")}
        </p>
      {/if}
      <div class="nk-inline-row">
        <button
          type="button"
          class="nk-button nk-button-primary"
          onclick={handleOpenCreatedRecord}
          data-testid="form-receipt-open-record"
        >
          {ft("tables.form.open_record_btn")}
        </button>
        <button
          type="button"
          class="nk-button"
          onclick={resetForAnother}
          data-testid="form-submit-another-btn"
        >
          {ft("tables.form.submit_another_btn")}
        </button>
      </div>
    </div>
  {:else if schema}
    <h4 class="nk-form-heading">{schema.title}</h4>
    {#if schema.description}
      <p class="nk-muted nk-form-desc">{schema.description}</p>
    {/if}

    {#if !schema.can_submit}
      <div class="nk-alert-error" role="status" data-testid="form-readonly-notice">
        {ft("tables.form.readonly_notice")}
      </div>
    {/if}

    <form class="nk-form-body" novalidate onsubmit={handleFormSubmit} data-testid="form-view-form">
      {#each schema.fields as f (f.field_uid)}
        {@const selectOpts = getSelectOptions(f)}
        <div class="nk-form-field">
          <label class="nk-form-label" for={`form-f-${f.field_uid}`}>
            <span>{f.name}</span>
            {#if f.is_required}
              <span class="nk-form-required" aria-hidden="true">*</span>
            {/if}
          </label>
          {#if f.help_text}
            <small class="nk-muted" id={`form-help-${f.field_uid}`}>{f.help_text}</small>
          {/if}
          {#if f.field_type === "checkbox"}
            <input
              id={`form-f-${f.field_uid}`}
              type="checkbox"
              aria-required={f.is_required ? "true" : undefined}
              aria-describedby={f.help_text ? `form-help-${f.field_uid}` : undefined}
              disabled={!schema.can_submit || submitting}
              checked={values[f.field_uid] === "true"}
              onchange={(e) => handleCheckboxChange(f.field_uid, e)}
              data-testid={`form-field-${f.field_uid}`}
            />
          {:else if (f.field_type === "status" || f.field_type === "single_select") && selectOpts.length > 0}
            <select
              id={`form-f-${f.field_uid}`}
              class="nk-input"
              aria-required={f.is_required ? "true" : undefined}
              aria-describedby={f.help_text ? `form-help-${f.field_uid}` : undefined}
              disabled={!schema.can_submit || submitting}
              value={values[f.field_uid] ?? ""}
              onchange={(e) => handleFieldInput(f.field_uid, e)}
              data-testid={`form-field-${f.field_uid}`}
            >
              <option value="">{ft("tables.select.none")}</option>
              {#each selectOpts as opt (opt.id)}
                <option value={opt.id}>{opt.label}</option>
              {/each}
            </select>
          {:else}
            <input
              id={`form-f-${f.field_uid}`}
              class="nk-input"
              type={inputTypeForField(f.field_type)}
              aria-required={f.is_required ? "true" : undefined}
              aria-describedby={f.help_text ? `form-help-${f.field_uid}` : undefined}
              disabled={!schema.can_submit || submitting}
              value={values[f.field_uid] ?? ""}
              oninput={(e) => handleFieldInput(f.field_uid, e)}
              data-testid={`form-field-${f.field_uid}`}
            />
          {/if}
        </div>
      {/each}

      <div class="nk-form-actions">
        <button
          type="submit"
          class="nk-button nk-button-primary"
          disabled={!schema.can_submit || submitting}
          data-testid="form-submit-btn"
        >
          {ft("tables.form.submit_btn")}
        </button>
      </div>
    </form>
  {/if}
</section>

<style>
  .nk-form-wrap {
    max-width: 42rem;
    padding: 1.25rem 1.4rem;
    background: var(--nk-surface-subtle);
    border: 1px solid var(--glass-border, var(--nk-hairline));
    border-radius: var(--nk-radius-lg, 18px);
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }
  .nk-form-heading {
    margin: 0;
    font-size: 1.05rem;
    color: var(--nk-text, #0f172a);
  }
  .nk-form-desc {
    margin: 0;
  }
  .nk-form-body {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }
  .nk-form-field {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
  }
  .nk-form-label {
    font-weight: 600;
    font-size: 0.9rem;
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
    color: var(--nk-text, #0f172a);
  }
  .nk-form-required {
    color: var(--nk-danger, #b91c1c);
  }
  .nk-form-actions {
    display: flex;
    gap: 0.5rem;
    padding-top: 0.25rem;
  }
  .nk-form-receipt {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }
  .nk-form-receipt-message,
  .nk-form-receipt-line {
    margin: 0;
  }
  .nk-form-code {
    font-family: var(--nk-font-mono, monospace);
    color: var(--nk-text, #0f172a);
    background: var(--nk-surface-subtle, #f1f5f9);
    padding: 0.1rem 0.35rem;
    border-radius: 4px;
    font-size: 0.85rem;
  }
  .nk-inline-row {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
    margin-top: 0.25rem;
  }
</style>

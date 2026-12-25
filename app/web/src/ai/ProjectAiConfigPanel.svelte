<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest } from "../api/client";
  import type { ApiError, Translator } from "../contracts/types";
  import type { Locale } from "../i18n/index";

  type PreAuthPolicyComponent = typeof import("./AiPreAuthPolicyPanel.svelte").default;

  interface GlossaryEntry {
    term: string;
    definition: string;
  }

  interface PromptTemplateEntry {
    name: string;
    template: string;
  }

  interface AllowedContentPolicy {
    allowed_resource_types: string[];
    allowed_fields: string[];
    excluded_fields: string[];
    allow_sensitive_fields: boolean;
  }

  interface AllowedActionsPolicy {
    allow_read: boolean;
    allow_draft: boolean;
    allow_mutate: boolean;
  }

  interface OutboundDataPolicy {
    allow_external_model: boolean;
    allowed_target_hosts: string[];
    strip_sensitive_fields: boolean;
  }

  interface ProjectAiConfig {
    project_uid: string;
    background: string;
    role_prompt: string;
    glossary: GlossaryEntry[];
    default_model_uid: string | null;
    reference_doc_uids: string[];
    prompt_templates: PromptTemplateEntry[];
    project_rules: string;
    allowed_content_policy: AllowedContentPolicy;
    allowed_actions_policy: AllowedActionsPolicy;
    outbound_data_policy: OutboundDataPolicy;
    updated_by_uid: string;
    updated_at_ms: number;
    version: number;
  }

  interface ModelOption {
    model_uid: string;
    name: string;
    model_id: string;
    enabled: boolean;
  }

  const RESOURCE_TYPES = ["doc", "task", "table", "record", "workbook", "file", "comment"] as const;

  let {
    t,
    locale = "zh-CN",
    projectUid,
    currentUserUid = "",
    canEdit = false,
    onClose,
  }: {
    t: Translator;
    locale?: Locale;
    projectUid: string;
    currentUserUid?: string;
    canEdit?: boolean;
    onClose: () => void;
  } = $props();

  let PreAuthPolicyComp = $state<PreAuthPolicyComponent | null>(null);

  let loading = $state(true);
  let saving = $state(false);
  let errMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);
  let models = $state<ModelOption[]>([]);

  // 10 Project AI Config attributes
  let background = $state("");
  let rolePrompt = $state("");
  let glossary = $state<GlossaryEntry[]>([]);
  let defaultModelUid = $state("");
  let referenceDocsText = $state("");
  let promptTemplates = $state<PromptTemplateEntry[]>([]);
  let projectRules = $state("");
  let allowedResourceTypes = $state<string[]>([]);
  let allowedFieldsText = $state("");
  let excludedFieldsText = $state("");
  let allowSensitiveFields = $state(false);
  let allowRead = $state(true);
  let allowDraft = $state(true);
  let allowMutate = $state(false);
  let allowExternalModel = $state(true);
  let allowedTargetHostsText = $state("");
  let stripSensitiveFields = $state(true);

  // Draft inputs for adding glossary / prompt template entries
  let newTerm = $state("");
  let newDefinition = $state("");
  let newTemplateName = $state("");
  let newTemplateBody = $state("");

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      const apiErr = err as ApiError;
      const translated = t(apiErr.message_id);
      if (translated && translated !== apiErr.message_id) {
        return translated;
      }
      if (apiErr.message) return apiErr.message;
    }
    return err instanceof Error ? err.message : t("system.error.internal");
  }

  function splitCsv(raw: string): string[] {
    return raw
      .split(/[\n,]+/)
      .map((s) => s.trim())
      .filter((s) => s.length > 0);
  }

  function applyConfig(cfg: ProjectAiConfig): void {
    background = cfg.background ?? "";
    rolePrompt = cfg.role_prompt ?? "";
    glossary = Array.isArray(cfg.glossary) ? cfg.glossary.map((g) => ({ ...g })) : [];
    defaultModelUid = cfg.default_model_uid ?? "";
    referenceDocsText = Array.isArray(cfg.reference_doc_uids) ? cfg.reference_doc_uids.join("\n") : "";
    promptTemplates = Array.isArray(cfg.prompt_templates)
      ? cfg.prompt_templates.map((p) => ({ ...p }))
      : [];
    projectRules = cfg.project_rules ?? "";
    allowedResourceTypes = Array.isArray(cfg.allowed_content_policy?.allowed_resource_types)
      ? [...cfg.allowed_content_policy.allowed_resource_types]
      : [];
    allowedFieldsText = Array.isArray(cfg.allowed_content_policy?.allowed_fields)
      ? cfg.allowed_content_policy.allowed_fields.join(", ")
      : "";
    excludedFieldsText = Array.isArray(cfg.allowed_content_policy?.excluded_fields)
      ? cfg.allowed_content_policy.excluded_fields.join(", ")
      : "";
    allowSensitiveFields = Boolean(cfg.allowed_content_policy?.allow_sensitive_fields);
    allowRead = cfg.allowed_actions_policy?.allow_read ?? true;
    allowDraft = cfg.allowed_actions_policy?.allow_draft ?? true;
    allowMutate = Boolean(cfg.allowed_actions_policy?.allow_mutate);
    allowExternalModel = cfg.outbound_data_policy?.allow_external_model ?? true;
    allowedTargetHostsText = Array.isArray(cfg.outbound_data_policy?.allowed_target_hosts)
      ? cfg.outbound_data_policy.allowed_target_hosts.join(", ")
      : "";
    stripSensitiveFields = cfg.outbound_data_policy?.strip_sensitive_fields ?? true;
  }

  async function loadConfig(): Promise<void> {
    loading = true;
    errMsg = null;
    try {
      const [cfgRes, modelsRes] = await Promise.all([
        apiRequest<{ config: ProjectAiConfig }>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/ai-config`,
        ),
        apiRequest<{ models: ModelOption[] }>("/api/v1/ai/models").catch(() => ({ models: [] })),
      ]);
      applyConfig(cfgRes.config);
      models = (modelsRes.models ?? []).filter((m) => m.enabled);
    } catch (e) {
      errMsg = formatErr(e);
    } finally {
      loading = false;
    }
  }

  function addGlossaryEntry(): void {
    const term = newTerm.trim();
    const definition = newDefinition.trim();
    if (!term || !definition || !canEdit) return;
    glossary = [...glossary, { term, definition }];
    newTerm = "";
    newDefinition = "";
  }

  function removeGlossaryEntry(idx: number): void {
    if (!canEdit) return;
    glossary = glossary.filter((_, i) => i !== idx);
  }

  function addPromptTemplate(): void {
    const name = newTemplateName.trim();
    const template = newTemplateBody.trim();
    if (!name || !template || !canEdit) return;
    promptTemplates = [...promptTemplates, { name, template }];
    newTemplateName = "";
    newTemplateBody = "";
  }

  function removePromptTemplate(idx: number): void {
    if (!canEdit) return;
    promptTemplates = promptTemplates.filter((_, i) => i !== idx);
  }

  function toggleResourceType(rt: string): void {
    if (!canEdit) return;
    if (allowedResourceTypes.includes(rt)) {
      allowedResourceTypes = allowedResourceTypes.filter((x) => x !== rt);
    } else {
      allowedResourceTypes = [...allowedResourceTypes, rt];
    }
  }

  function resourceTypeLabelKey(rt: string): string {
    return `ai.project_config.type_${rt}`;
  }

  async function handleSave(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!canEdit || saving) return;
    saving = true;
    errMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{ config: ProjectAiConfig }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai-config`,
        {
          method: "PUT",
          csrf: true,
          body: {
            background: background.trim(),
            role_prompt: rolePrompt.trim(),
            glossary,
            default_model_uid: defaultModelUid.trim() || null,
            reference_doc_uids: splitCsv(referenceDocsText),
            prompt_templates: promptTemplates,
            project_rules: projectRules.trim(),
            allowed_content_policy: {
              allowed_resource_types: allowedResourceTypes,
              allowed_fields: splitCsv(allowedFieldsText),
              excluded_fields: splitCsv(excludedFieldsText),
              allow_sensitive_fields: allowSensitiveFields,
            },
            allowed_actions_policy: {
              allow_read: allowRead,
              allow_draft: allowDraft,
              allow_mutate: allowMutate,
            },
            outbound_data_policy: {
              allow_external_model: allowExternalModel,
              allowed_target_hosts: splitCsv(allowedTargetHostsText),
              strip_sensitive_fields: stripSensitiveFields,
            },
          },
        },
      );
      applyConfig(res.config);
      infoMsg = t("ai.project_config.saved");
    } catch (e) {
      errMsg = formatErr(e);
    } finally {
      saving = false;
    }
  }

  onMount(() => {
    void loadConfig();
    void import("./AiPreAuthPolicyPanel.svelte").then((m) => {
      PreAuthPolicyComp = m.default;
    });
  });
</script>

<section class="nk-card" data-testid="project-ai-config-panel">
  <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
    <h2 style="margin: 0;">{t("ai.project_config.title")}</h2>
    <button
      type="button"
      class="nk-button"
      data-testid="ai-config-close-btn"
      onclick={onClose}
    >
      {t("ai.project_config.close")}
    </button>
  </div>

  <p class="nk-muted" style="margin-top: 0;" data-testid="ai-config-no-keys-notice">
    {t("ai.project_config.no_keys_notice")}
  </p>

  {#if !canEdit}
    <p class="nk-muted" data-testid="ai-config-readonly-notice">
      {t("ai.project_config.readonly_notice")}
    </p>
  {/if}

  {#if errMsg}
    <div class="nk-alert-error" role="alert" data-testid="ai-config-error">{errMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="ai-config-saved">{infoMsg}</div>
  {/if}

  {#if loading}
    <p class="nk-muted">{t("system.status.loading")}</p>
  {:else}
    <form onsubmit={handleSave} style="display: flex; flex-direction: column; gap: 0.85rem;">
      <!-- 1. Project background -->
      <div class="nk-field">
        <label for="nk-ai-cfg-background">{t("ai.project_config.background")}</label>
        <textarea
          id="nk-ai-cfg-background"
          class="nk-input"
          rows="2"
          disabled={!canEdit}
          data-testid="ai-config-background"
          bind:value={background}
        ></textarea>
      </div>

      <!-- 2. Role prompt -->
      <div class="nk-field">
        <label for="nk-ai-cfg-role">{t("ai.project_config.role_prompt")}</label>
        <textarea
          id="nk-ai-cfg-role"
          class="nk-input"
          rows="2"
          disabled={!canEdit}
          data-testid="ai-config-role"
          bind:value={rolePrompt}
        ></textarea>
      </div>

      <!-- 3. Glossary -->
      <div>
        <h3 style="margin: 0 0 0.35rem 0; font-size: 0.95rem;">{t("ai.project_config.glossary")}</h3>
        {#if glossary.length > 0}
          <ul class="nk-list" style="margin-bottom: 0.45rem;" data-testid="ai-config-glossary-list">
            {#each glossary as item, idx (`${idx}:${item.term}`)}
              <li class="nk-list-item">
                <span><strong>{item.term}</strong>: {item.definition}</span>
                {#if canEdit}
                  <button
                    type="button"
                    class="nk-button"
                    onclick={() => removeGlossaryEntry(idx)}
                  >
                    {t("ai.project_config.remove_item")}
                  </button>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
        {#if canEdit}
          <div class="nk-row" style="gap: 0.45rem; flex-wrap: wrap;">
            <label class="nk-sr-only" for="nk-ai-cfg-term">{t("ai.project_config.glossary_term")}</label>
            <input
              id="nk-ai-cfg-term"
              class="nk-input"
              style="flex: 1; min-width: 8rem;"
              type="text"
              placeholder={t("ai.project_config.glossary_term")}
              data-testid="ai-config-glossary-term"
              bind:value={newTerm}
            />
            <label class="nk-sr-only" for="nk-ai-cfg-def">{t("ai.project_config.glossary_definition")}</label>
            <input
              id="nk-ai-cfg-def"
              class="nk-input"
              style="flex: 2; min-width: 12rem;"
              type="text"
              placeholder={t("ai.project_config.glossary_definition")}
              data-testid="ai-config-glossary-def"
              bind:value={newDefinition}
            />
            <button
              type="button"
              class="nk-button"
              data-testid="ai-config-glossary-add"
              onclick={addGlossaryEntry}
            >
              {t("ai.project_config.glossary_add")}
            </button>
          </div>
        {/if}
      </div>

      <!-- 4. Default model -->
      <div class="nk-field">
        <label for="nk-ai-cfg-model">{t("ai.project_config.default_model")}</label>
        <select
          id="nk-ai-cfg-model"
          class="nk-input"
          disabled={!canEdit}
          data-testid="ai-config-default-model"
          bind:value={defaultModelUid}
        >
          <option value="">{t("ai.project_config.default_model_inherit")}</option>
          {#if defaultModelUid && !models.some((m) => m.model_uid === defaultModelUid)}
            <option value={defaultModelUid}>{defaultModelUid}</option>
          {/if}
          {#each models as m (m.model_uid)}
            <option value={m.model_uid}>{m.name} ({m.model_id})</option>
          {/each}
        </select>
      </div>

      <!-- 5. Reference docs -->
      <div class="nk-field">
        <label for="nk-ai-cfg-ref-docs">{t("ai.project_config.reference_docs")}</label>
        <textarea
          id="nk-ai-cfg-ref-docs"
          class="nk-input"
          rows="2"
          disabled={!canEdit}
          data-testid="ai-config-ref-docs"
          bind:value={referenceDocsText}
        ></textarea>
      </div>

      <!-- 6. Prompt templates -->
      <div>
        <h3 style="margin: 0 0 0.35rem 0; font-size: 0.95rem;">{t("ai.project_config.prompt_templates")}</h3>
        {#if promptTemplates.length > 0}
          <ul class="nk-list" style="margin-bottom: 0.45rem;" data-testid="ai-config-templates-list">
            {#each promptTemplates as tpl, idx (`${idx}:${tpl.name}`)}
              <li class="nk-list-item">
                <span><strong>{tpl.name}</strong>: {tpl.template}</span>
                {#if canEdit}
                  <button
                    type="button"
                    class="nk-button"
                    onclick={() => removePromptTemplate(idx)}
                  >
                    {t("ai.project_config.remove_item")}
                  </button>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
        {#if canEdit}
          <div class="nk-row" style="gap: 0.45rem; flex-wrap: wrap;">
            <label class="nk-sr-only" for="nk-ai-cfg-tpl-name">{t("ai.project_config.template_name")}</label>
            <input
              id="nk-ai-cfg-tpl-name"
              class="nk-input"
              style="flex: 1; min-width: 8rem;"
              type="text"
              placeholder={t("ai.project_config.template_name")}
              data-testid="ai-config-template-name"
              bind:value={newTemplateName}
            />
            <label class="nk-sr-only" for="nk-ai-cfg-tpl-body">{t("ai.project_config.template_body")}</label>
            <input
              id="nk-ai-cfg-tpl-body"
              class="nk-input"
              style="flex: 2; min-width: 12rem;"
              type="text"
              placeholder={t("ai.project_config.template_body")}
              data-testid="ai-config-template-body"
              bind:value={newTemplateBody}
            />
            <button
              type="button"
              class="nk-button"
              data-testid="ai-config-template-add"
              onclick={addPromptTemplate}
            >
              {t("ai.project_config.template_add")}
            </button>
          </div>
        {/if}
      </div>

      <!-- 7. Project rules -->
      <div class="nk-field">
        <label for="nk-ai-cfg-rules">{t("ai.project_config.project_rules")}</label>
        <textarea
          id="nk-ai-cfg-rules"
          class="nk-input"
          rows="2"
          disabled={!canEdit}
          data-testid="ai-config-rules"
          bind:value={projectRules}
        ></textarea>
      </div>

      <!-- 8. Allowed content & fields -->
      <fieldset style="border: 1px solid var(--nk-border, #cbd5e1); border-radius: 6px; padding: 0.65rem;">
        <legend style="font-weight: 600;">{t("ai.project_config.allowed_content")}</legend>
        <div style="margin-bottom: 0.5rem;">
          <span class="nk-muted" style="display: block; margin-bottom: 0.3rem;">
            {t("ai.project_config.allowed_types")}
          </span>
          <div class="nk-row" style="gap: 0.65rem; flex-wrap: wrap;">
            {#each RESOURCE_TYPES as rt (rt)}
              <label style="display: inline-flex; align-items: center; gap: 0.3rem;">
                <input
                  type="checkbox"
                  disabled={!canEdit}
                  checked={allowedResourceTypes.includes(rt)}
                  data-testid={`ai-config-type-${rt}`}
                  onchange={() => toggleResourceType(rt)}
                />
                <span>{t(resourceTypeLabelKey(rt))}</span>
              </label>
            {/each}
          </div>
        </div>
        <div class="nk-field">
          <label for="nk-ai-cfg-allowed-fields">{t("ai.project_config.allowed_fields")}</label>
          <input
            id="nk-ai-cfg-allowed-fields"
            class="nk-input"
            type="text"
            disabled={!canEdit}
            data-testid="ai-config-allowed-fields"
            bind:value={allowedFieldsText}
          />
        </div>
        <div class="nk-field">
          <label for="nk-ai-cfg-excluded-fields">{t("ai.project_config.excluded_fields")}</label>
          <input
            id="nk-ai-cfg-excluded-fields"
            class="nk-input"
            type="text"
            disabled={!canEdit}
            data-testid="ai-config-excluded-fields"
            bind:value={excludedFieldsText}
          />
        </div>
        <label style="display: inline-flex; align-items: center; gap: 0.4rem;">
          <input
            type="checkbox"
            disabled={!canEdit}
            data-testid="ai-config-allow-sensitive"
            bind:checked={allowSensitiveFields}
          />
          <span>{t("ai.project_config.allow_sensitive")}</span>
        </label>
      </fieldset>

      <!-- 9. Allowed actions -->
      <fieldset style="border: 1px solid var(--nk-border, #cbd5e1); border-radius: 6px; padding: 0.65rem;">
        <legend style="font-weight: 600;">{t("ai.project_config.allowed_actions")}</legend>
        <div class="nk-row" style="gap: 0.9rem; flex-wrap: wrap;">
          <label style="display: inline-flex; align-items: center; gap: 0.4rem;">
            <input
              type="checkbox"
              disabled={!canEdit}
              data-testid="ai-config-allow-read"
              bind:checked={allowRead}
            />
            <span>{t("ai.project_config.action_read")}</span>
          </label>
          <label style="display: inline-flex; align-items: center; gap: 0.4rem;">
            <input
              type="checkbox"
              disabled={!canEdit}
              data-testid="ai-config-allow-draft"
              bind:checked={allowDraft}
            />
            <span>{t("ai.project_config.action_draft")}</span>
          </label>
          <label style="display: inline-flex; align-items: center; gap: 0.4rem;">
            <input
              type="checkbox"
              disabled={!canEdit}
              data-testid="ai-config-allow-mutate"
              bind:checked={allowMutate}
            />
            <span>{t("ai.project_config.action_mutate")}</span>
          </label>
        </div>
      </fieldset>

      <!-- 10. Outbound data policy -->
      <fieldset style="border: 1px solid var(--nk-border, #cbd5e1); border-radius: 6px; padding: 0.65rem;">
        <legend style="font-weight: 600;">{t("ai.project_config.outbound_policy")}</legend>
        <div class="nk-row" style="gap: 0.9rem; flex-wrap: wrap; margin-bottom: 0.5rem;">
          <label style="display: inline-flex; align-items: center; gap: 0.4rem;">
            <input
              type="checkbox"
              disabled={!canEdit}
              data-testid="ai-config-allow-external"
              bind:checked={allowExternalModel}
            />
            <span>{t("ai.project_config.allow_external")}</span>
          </label>
          <label style="display: inline-flex; align-items: center; gap: 0.4rem;">
            <input
              type="checkbox"
              disabled={!canEdit}
              data-testid="ai-config-strip-sensitive"
              bind:checked={stripSensitiveFields}
            />
            <span>{t("ai.project_config.strip_sensitive")}</span>
          </label>
        </div>
        <div class="nk-field" style="margin-bottom: 0;">
          <label for="nk-ai-cfg-hosts">{t("ai.project_config.allowed_hosts")}</label>
          <input
            id="nk-ai-cfg-hosts"
            class="nk-input"
            type="text"
            disabled={!canEdit}
            data-testid="ai-config-allowed-hosts"
            bind:value={allowedTargetHostsText}
          />
        </div>
      </fieldset>

      {#if canEdit}
        <div class="nk-row" style="gap: 0.5rem;">
          <button
            type="submit"
            class="nk-button nk-button-primary"
            disabled={saving}
            data-testid="ai-config-save-btn"
          >
            {saving ? t("ai.project_config.saving") : t("ai.project_config.save_btn")}
          </button>
        </div>
      {/if}
    </form>
  {/if}

  {#if PreAuthPolicyComp}
    <PreAuthPolicyComp {t} {locale} {projectUid} {currentUserUid} {canEdit} />
  {/if}
</section>

<script lang="ts">
  import { apiRequest } from "../api/client";
  import {
    countSelectedPlanItems,
    formatPlanningError,
    makePlanningIdempotencyKey,
    projectPlanStatusLabel,
    type ProjectPlanDetail,
  } from "./planningHelpers";
  import {
    countWorkspaceDraftResources,
    isDraftItemSelected,
    workspacePlanStatusKey,
    type FullWorkspacePlanDetail,
  } from "./insightsHelpers";
  import type { Locale } from "../i18n/index";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  const TEMPLATE_KEYS = [
    "software_dev",
    "asset_management",
    "web_ops",
    "finance_records",
    "knowledge_base",
    "personal_todo",
  ] as const;

  let {
    t,
    locale = "zh-CN",
    userUid,
    onClose,
    onCreated,
  }: {
    t: Translator;
    locale?: Locale;
    userUid: string;
    onClose: () => void;
    onCreated: (projectUid: string) => void;
  } = $props();

  let prompt = $state("");
  let projectName = $state("");
  let templateKey = $state("software_dev");
  let timezone = $state("Asia/Shanghai");
  let fullWorkspaceMode = $state(false);

  let plan = $state<ProjectPlanDetail | null>(null);
  let wsPlan = $state<FullWorkspacePlanDetail | null>(null);
  let commitIdempotencyKey = $state("");
  let previewing = $state(false);
  let togglingKey = $state<string | null>(null);
  let committing = $state(false);
  let errMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  const counts = $derived(countSelectedPlanItems(plan));
  const wsCounts = $derived(countWorkspaceDraftResources(wsPlan));

  async function handlePreview(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!prompt.trim() || previewing) {
      if (!prompt.trim()) errMsg = t("ai.planning.error.empty_prompt");
      return;
    }
    previewing = true;
    errMsg = null;
    infoMsg = null;
    try {
      if (fullWorkspaceMode) {
        plan = null;
        const idemKey = makePlanningIdempotencyKey("wsp");
        const res = await apiRequest<{ workspace_plan: FullWorkspacePlanDetail }>(
          "/api/v1/ai/full-workspace-plans/preview",
          {
            method: "POST",
            csrf: true,
            body: {
              prompt: prompt.trim(),
              project_name: projectName.trim() || undefined,
              template_key: templateKey,
              timezone,
              locale,
              idempotency_key: idemKey,
              include_docs: true,
              include_tables: true,
              include_workbooks: true,
            },
          },
        );
        wsPlan = res.workspace_plan;
        commitIdempotencyKey = res.workspace_plan.idempotency_key || idemKey;
      } else {
        wsPlan = null;
        const idemKey = makePlanningIdempotencyKey("ppl");
        const res = await apiRequest<{ project_plan: ProjectPlanDetail }>(
          "/api/v1/ai/project-plans/preview",
          {
            method: "POST",
            csrf: true,
            body: {
              prompt: prompt.trim(),
              project_name: projectName.trim() || undefined,
              template_key: templateKey,
              timezone,
              locale,
              idempotency_key: idemKey,
            },
          },
        );
        plan = res.project_plan;
        commitIdempotencyKey = res.project_plan.idempotency_key || idemKey;
      }
    } catch (e) {
      errMsg = formatPlanningError(t, e);
    } finally {
      previewing = false;
    }
  }

  async function handleWsToggle(itemKey: string, nextSelected: boolean): Promise<void> {
    if (!wsPlan || togglingKey || wsPlan.status === "committed") return;
    togglingKey = itemKey;
    errMsg = null;
    try {
      const res = await apiRequest<{ workspace_plan: FullWorkspacePlanDetail }>(
        `/api/v1/ai/full-workspace-plans/${encodeURIComponent(wsPlan.workspace_plan_uid)}/items`,
        {
          method: "PATCH",
          csrf: true,
          body: {
            toggles: [{ item_key: itemKey, selected: nextSelected }],
          },
        },
      );
      wsPlan = res.workspace_plan;
    } catch (e) {
      errMsg = formatPlanningError(t, e);
    } finally {
      togglingKey = null;
    }
  }

  async function handleWsCommit(): Promise<void> {
    if (!wsPlan || committing) return;
    committing = true;
    errMsg = null;
    infoMsg = null;
    try {
      const idem =
        commitIdempotencyKey || wsPlan.idempotency_key || makePlanningIdempotencyKey("wsp");
      commitIdempotencyKey = idem;
      const res = await apiRequest<{ workspace_plan: FullWorkspacePlanDetail }>(
        `/api/v1/ai/full-workspace-plans/${encodeURIComponent(wsPlan.workspace_plan_uid)}/commit`,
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
      wsPlan = res.workspace_plan;
      infoMsg = t("ai.ws_plan.committed_notice");
    } catch (e) {
      errMsg = formatPlanningError(t, e);
    } finally {
      committing = false;
    }
  }

  async function handleToggle(itemKey: string, nextSelected: boolean): Promise<void> {
    if (!plan || togglingKey || plan.status === "committed" || plan.status === "succeeded") return;
    togglingKey = itemKey;
    errMsg = null;
    try {
      const res = await apiRequest<{ project_plan: ProjectPlanDetail }>(
        `/api/v1/ai/project-plans/${encodeURIComponent(plan.project_plan_uid)}/items`,
        {
          method: "PATCH",
          csrf: true,
          body: {
            toggles: [{ item_key: itemKey, selected: nextSelected }],
          },
        },
      );
      plan = res.project_plan;
    } catch (e) {
      errMsg = formatPlanningError(t, e);
    } finally {
      togglingKey = null;
    }
  }

  async function handleCommit(): Promise<void> {
    if (!plan || committing) return;
    committing = true;
    errMsg = null;
    infoMsg = null;
    try {
      const idem = commitIdempotencyKey || plan.idempotency_key || makePlanningIdempotencyKey("ppl");
      commitIdempotencyKey = idem;
      const res = await apiRequest<{ project_plan: ProjectPlanDetail; project_uid?: string }>(
        `/api/v1/ai/project-plans/${encodeURIComponent(plan.project_plan_uid)}/commit`,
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
      plan = res.project_plan;
      infoMsg = t("ai.planning.committed_notice");
    } catch (e) {
      errMsg = formatPlanningError(t, e);
    } finally {
      committing = false;
    }
  }
</script>

<section
  class="nk-card nk-planner-modal"
  aria-label={t("ai.planning.modal_title")}
  data-testid="ai-project-planner-modal"
>
  <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
    <h2 style="margin: 0;">{t("ai.planning.modal_title")}</h2>
    <button
      type="button"
      class="nk-button"
      data-testid="ai-planner-close-btn"
      onclick={onClose}
    >
      {t("ai.planning.close")}
    </button>
  </div>

  <p class="nk-muted" style="margin-top: 0;">{t("ai.planning.preview_readonly_note")}</p>

  {#if errMsg}
    <p class="nk-alert-error" role="alert" data-testid="ai-planner-error">{errMsg}</p>
  {/if}
  {#if infoMsg}
    <p class="nk-alert-success" role="status" data-testid="ai-planner-notice">{infoMsg}</p>
  {/if}

  <form onsubmit={handlePreview} class="nk-planner-form" data-testid="ai-planner-form">
    <div class="nk-field">
      <label for="nk-ai-planner-prompt">{t("ai.planning.prompt_label")}</label>
      <textarea
        id="nk-ai-planner-prompt"
        class="nk-input"
        rows="3"
        placeholder={t("ai.planning.prompt_placeholder")}
        data-testid="ai-planner-prompt"
        bind:value={prompt}
      ></textarea>
    </div>

    <div class="nk-planner-grid">
      <div class="nk-field">
        <label for="nk-ai-planner-name">{t("ai.planning.project_name_label")}</label>
        <input
          id="nk-ai-planner-name"
          class="nk-input"
          type="text"
          data-testid="ai-planner-name"
          bind:value={projectName}
        />
      </div>
      <div class="nk-field">
        <label for="nk-ai-planner-template">{t("ai.planning.template_label")}</label>
        <select
          id="nk-ai-planner-template"
          class="nk-input"
          data-testid="ai-planner-template"
          bind:value={templateKey}
        >
          {#each TEMPLATE_KEYS as tk (tk)}
            <option value={tk}>{t(`projects.template.kind.${tk}`)}</option>
          {/each}
        </select>
      </div>
    </div>

    <div class="nk-row" style="justify-content: space-between; flex-wrap: wrap; gap: 0.5rem;">
      <label class="nk-planner-check">
        <input
          type="checkbox"
          bind:checked={fullWorkspaceMode}
          data-testid="ai-planner-full-workspace-toggle"
        />
        <span>{t("ai.ws_plan.mode_toggle")}</span>
      </label>
      <button
        type="submit"
        class="nk-button nk-button-primary"
        disabled={previewing || !prompt.trim()}
        data-testid="ai-planner-preview-btn"
      >
        {previewing ? t("ai.planning.previewing") : t("ai.planning.preview_btn")}
      </button>
    </div>
  </form>

  {#if wsPlan}
    <div class="nk-planner-preview" data-testid="ai-ws-plan-preview">
      <div class="nk-planner-box">
        <h3 class="nk-planner-subtitle">{t("ai.ws_plan.preview_title")}</h3>
        <dl class="nk-planner-dl">
          <div>
            <dt>{t("ai.planning.meta_name")}</dt>
            <dd data-testid="ai-ws-draft-name">{wsPlan.project_draft?.name || projectName}</dd>
          </div>
          <div>
            <dt>{t("ai.planning.meta_status")}</dt>
            <dd data-testid="ai-ws-status" data-plan-status={wsPlan.status}>
              {t(workspacePlanStatusKey(wsPlan.status))}
            </dd>
          </div>
          <div>
            <dt>{t("ai.ws_plan.meta_counts")}</dt>
            <dd data-testid="ai-ws-selected-summary">
              {t("ai.ws_plan.selected_summary", {
                modules: wsCounts.modules,
                lists: wsCounts.lists,
                tasks: wsCounts.tasks,
                docs: wsCounts.docs,
                tables: wsCounts.tables,
                workbooks: wsCounts.workbooks,
              })}
            </dd>
          </div>
        </dl>
      </div>

      {#if wsPlan.modules_draft.length > 0}
        <div class="nk-planner-box">
          <h3 class="nk-planner-subtitle">{t("ai.planning.modules_title")}</h3>
          <div class="nk-row" style="gap: 0.65rem; flex-wrap: wrap;">
            {#each wsPlan.modules_draft as mod (mod.item_key)}
              {@const checked = isDraftItemSelected(mod)}
              <label class="nk-planner-check">
                <input
                  type="checkbox"
                  {checked}
                  disabled={togglingKey === mod.item_key || wsPlan.status === "committed"}
                  data-testid={`ai-ws-toggle-${mod.item_key}`}
                  onchange={() => void handleWsToggle(mod.item_key, !checked)}
                />
                <span>{mod.config_label || mod.label || mod.title || mod.item_key} ({mod.kind || ""})</span>
              </label>
            {/each}
          </div>
        </div>
      {/if}

      {#if wsPlan.tasks_draft.length > 0}
        <div class="nk-planner-box">
          <h3 class="nk-planner-subtitle">{t("ai.planning.tasks_title")}</h3>
          <div class="nk-row" style="gap: 0.65rem; flex-wrap: wrap;">
            {#each wsPlan.tasks_draft as tsk (tsk.item_key)}
              {@const checked = isDraftItemSelected(tsk)}
              <label class="nk-planner-check">
                <input
                  type="checkbox"
                  {checked}
                  disabled={togglingKey === tsk.item_key || wsPlan.status === "committed"}
                  data-testid={`ai-ws-toggle-${tsk.item_key}`}
                  onchange={() => void handleWsToggle(tsk.item_key, !checked)}
                />
                <span>{tsk.title || tsk.name || tsk.item_key}</span>
              </label>
            {/each}
          </div>
        </div>
      {/if}

      {#if wsPlan.docs_draft.length > 0}
        <div class="nk-planner-box">
          <h3 class="nk-planner-subtitle">{t("ai.ws_plan.docs_title")}</h3>
          <div class="nk-row" style="gap: 0.65rem; flex-wrap: wrap;">
            {#each wsPlan.docs_draft as doc (doc.item_key)}
              {@const checked = isDraftItemSelected(doc)}
              <label class="nk-planner-check">
                <input
                  type="checkbox"
                  {checked}
                  disabled={togglingKey === doc.item_key || wsPlan.status === "committed"}
                  data-testid={`ai-ws-toggle-${doc.item_key}`}
                  onchange={() => void handleWsToggle(doc.item_key, !checked)}
                />
                <span>{doc.title || doc.name || doc.item_key}</span>
              </label>
            {/each}
          </div>
        </div>
      {/if}

      {#if wsPlan.tables_draft.length > 0}
        <div class="nk-planner-box">
          <h3 class="nk-planner-subtitle">{t("ai.ws_plan.tables_title")}</h3>
          <div class="nk-row" style="gap: 0.65rem; flex-wrap: wrap;">
            {#each wsPlan.tables_draft as tbl (tbl.item_key)}
              {@const checked = isDraftItemSelected(tbl)}
              <label class="nk-planner-check">
                <input
                  type="checkbox"
                  {checked}
                  disabled={togglingKey === tbl.item_key || wsPlan.status === "committed"}
                  data-testid={`ai-ws-toggle-${tbl.item_key}`}
                  onchange={() => void handleWsToggle(tbl.item_key, !checked)}
                />
                <span>{tbl.name || tbl.title || tbl.item_key}</span>
              </label>
            {/each}
          </div>
        </div>
      {/if}

      {#if wsPlan.workbooks_draft.length > 0}
        <div class="nk-planner-box">
          <h3 class="nk-planner-subtitle">{t("ai.ws_plan.workbooks_title")}</h3>
          <div class="nk-row" style="gap: 0.65rem; flex-wrap: wrap;">
            {#each wsPlan.workbooks_draft as wb (wb.item_key)}
              {@const checked = isDraftItemSelected(wb)}
              <label class="nk-planner-check">
                <input
                  type="checkbox"
                  {checked}
                  disabled={togglingKey === wb.item_key || wsPlan.status === "committed"}
                  data-testid={`ai-ws-toggle-${wb.item_key}`}
                  onchange={() => void handleWsToggle(wb.item_key, !checked)}
                />
                <span>{wb.name || wb.title || wb.item_key}</span>
              </label>
            {/each}
          </div>
        </div>
      {/if}

      {#if wsPlan.cross_links.length > 0}
        <div class="nk-planner-box" data-testid="ai-ws-cross-links">
          <h3 class="nk-planner-subtitle">{t("ai.ws_plan.cross_links_title")}</h3>
          <ul style="margin: 0; padding-left: 1.1rem; font-size: 0.84rem;">
            {#each wsPlan.cross_links as cl, idx (`cl:${idx}`)}
              <li>
                {cl.link_kind || cl.label || `${cl.from_kind ?? ""} -> ${cl.to_kind ?? ""}`}
                {#if cl.verified}
                  ({t("ai.ws_plan.link_verified")})
                {/if}
              </li>
            {/each}
          </ul>
        </div>
      {/if}

      <div class="nk-row" style="justify-content: flex-end; gap: 0.5rem;">
        {#if wsPlan.status !== "committed"}
          <button
            type="button"
            class="nk-button nk-button-primary"
            disabled={committing || !wsPlan.valid_for_commit}
            data-testid="ai-ws-commit-btn"
            onclick={() => void handleWsCommit()}
          >
            {committing ? t("ai.planning.committing") : t("ai.ws_plan.commit_btn")}
          </button>
        {/if}
        {#if wsPlan.created_project_uid}
          <button
            type="button"
            class="nk-button nk-button-primary"
            data-testid="ai-ws-open-project-btn"
            onclick={() => onCreated(wsPlan!.created_project_uid!)}
          >
            {t("ai.planning.open_created_btn")}
          </button>
        {/if}
      </div>
    </div>
  {/if}

  {#if plan}
    <div class="nk-planner-preview" data-testid="ai-planner-preview">
      <div class="nk-planner-box">
        <h3 class="nk-planner-subtitle">{t("ai.planning.draft_meta_title")}</h3>
        <dl class="nk-planner-dl">
          <div>
            <dt>{t("ai.planning.meta_name")}</dt>
            <dd data-testid="ai-planner-draft-name">{plan.project_draft.name}</dd>
          </div>
          <div>
            <dt>{t("ai.planning.meta_template")}</dt>
            <dd>{plan.template_key}</dd>
          </div>
          <div>
            <dt>{t("ai.planning.meta_status")}</dt>
            <dd data-testid="ai-planner-status" data-plan-status={plan.status}>
              {projectPlanStatusLabel(t, plan.status)}
            </dd>
          </div>
          <div>
            <dt>{t("ai.planning.meta_auth_scope")}</dt>
            <dd data-testid="ai-planner-auth-scope">
              {t("ai.planning.auth_scope_value", {
                initiator: plan.auth_scope?.initiator_uid || plan.initiator_uid || userUid,
              })}
            </dd>
          </div>
        </dl>
        <p class="nk-muted" style="margin: 0.4rem 0 0 0;" data-testid="ai-planner-selected-summary">
          {t("ai.planning.selected_summary", {
            modules: counts.modules,
            lists: counts.lists,
            tasks: counts.tasks,
          })}
        </p>
      </div>

      {#if plan.modules_draft.length > 0}
        <div class="nk-planner-box">
          <h3 class="nk-planner-subtitle">{t("ai.planning.modules_title")}</h3>
          <div class="nk-row" style="gap: 0.65rem; flex-wrap: wrap;">
            {#each plan.modules_draft as mod (mod.item_key)}
              <label class="nk-planner-check">
                <input
                  type="checkbox"
                  checked={mod.selected}
                  disabled={togglingKey === mod.item_key || plan.status === "committed"}
                  data-testid={`ai-planner-toggle-${mod.item_key}`}
                  onchange={() => void handleToggle(mod.item_key, !mod.selected)}
                />
                <span>{mod.label} ({mod.kind})</span>
              </label>
            {/each}
          </div>
        </div>
      {/if}

      {#if plan.lists_draft.length > 0}
        <div class="nk-planner-box">
          <h3 class="nk-planner-subtitle">{t("ai.planning.lists_title")}</h3>
          <div class="nk-row" style="gap: 0.65rem; flex-wrap: wrap;">
            {#each plan.lists_draft as lst (lst.item_key)}
              <label class="nk-planner-check">
                <input
                  type="checkbox"
                  checked={lst.selected}
                  disabled={togglingKey === lst.item_key || plan.status === "committed"}
                  data-testid={`ai-planner-toggle-${lst.item_key}`}
                  onchange={() => void handleToggle(lst.item_key, !lst.selected)}
                />
                <span>{lst.name}</span>
              </label>
            {/each}
          </div>
        </div>
      {/if}

      {#if plan.tasks_draft.length > 0}
        <div class="nk-planner-box">
          <h3 class="nk-planner-subtitle">{t("ai.planning.tasks_title")}</h3>
          <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
          <div
            class="nk-planner-table-wrap"
            role="region"
            aria-label={t("ai.planning.tasks_title")}
            tabindex="0"
          >
            <table class="nk-planner-table" data-testid="ai-planner-tasks-table">
              <thead>
                <tr>
                  <th scope="col">{t("ai.planning.col_keep")}</th>
                  <th scope="col">{t("ai.planning.col_item")}</th>
                  <th scope="col">{t("ai.planning.col_group")}</th>
                  <th scope="col">{t("ai.planning.col_assignee")}</th>
                </tr>
              </thead>
              <tbody>
                {#each plan.tasks_draft as tsk (tsk.item_key)}
                  <tr data-testid={`ai-planner-task-row-${tsk.item_key}`}>
                    <td>
                      <label class="nk-sr-only" for={`nk-ppl-chk-${tsk.item_key}`}>
                        {tsk.title}
                      </label>
                      <input
                        id={`nk-ppl-chk-${tsk.item_key}`}
                        type="checkbox"
                        checked={tsk.selected}
                        disabled={togglingKey === tsk.item_key || plan.status === "committed"}
                        data-testid={`ai-planner-toggle-${tsk.item_key}`}
                        onchange={() => void handleToggle(tsk.item_key, !tsk.selected)}
                      />
                    </td>
                    <td>{tsk.title}</td>
                    <td>{tsk.list_name || t("ai.plan.none")}</td>
                    <td>{tsk.assignee_uid || t("ai.plan.none")}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        </div>
      {/if}

      <div class="nk-row" style="justify-content: flex-end; gap: 0.5rem;">
        {#if plan.status !== "committed" && plan.status !== "succeeded"}
          <button
            type="button"
            class="nk-button nk-button-primary"
            disabled={committing}
            data-testid={plan.status === "partial_failed"
              ? "ai-planner-retry-btn"
              : "ai-planner-commit-btn"}
            onclick={() => void handleCommit()}
          >
            {#if committing}
              {t("ai.planning.committing")}
            {:else if plan.status === "partial_failed"}
              {t("ai.planning.retry_btn")}
            {:else}
              {t("ai.planning.commit_btn")}
            {/if}
          </button>
        {/if}
        {#if plan.created_project_uid}
          <button
            type="button"
            class="nk-button nk-button-primary"
            data-testid="ai-planner-open-project-btn"
            onclick={() => onCreated(plan!.created_project_uid!)}
          >
            {t("ai.planning.open_created_btn")}
          </button>
        {/if}
      </div>
    </div>
  {/if}
</section>

<style>
  .nk-planner-modal {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }

  .nk-planner-form {
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .nk-planner-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(14rem, 1fr));
    gap: 0.55rem;
  }

  .nk-planner-grid .nk-field {
    margin-bottom: 0;
  }

  .nk-planner-preview {
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
    border-top: 1px solid var(--nk-border, #cbd5e1);
    padding-top: 0.75rem;
  }

  .nk-planner-box {
    background: var(--nk-bg, #f8fafc);
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: 6px;
    padding: 0.65rem;
  }

  .nk-planner-subtitle {
    margin: 0 0 0.45rem 0;
    font-size: 0.92rem;
  }

  .nk-planner-dl {
    margin: 0;
    display: grid;
    gap: 0.25rem;
    font-size: 0.85rem;
  }

  .nk-planner-dl > div {
    display: flex;
    justify-content: space-between;
    gap: 0.5rem;
  }

  .nk-planner-dl dt {
    font-weight: 600;
    color: var(--nk-text-muted, #475569);
  }

  .nk-planner-dl dd {
    margin: 0;
    text-align: right;
  }

  .nk-planner-check {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    font-size: 0.86rem;
  }

  .nk-planner-table-wrap {
    overflow-x: auto;
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: 6px;
    background: var(--nk-surface, #ffffff);
  }

  .nk-planner-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.84rem;
  }

  .nk-planner-table th,
  .nk-planner-table td {
    text-align: left;
    padding: 0.45rem 0.55rem;
    border-bottom: 1px solid var(--nk-border, #cbd5e1);
  }

  .nk-planner-table thead th {
    background: var(--nk-bg, #f8fafc);
    font-weight: 600;
  }

  .nk-sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    margin: -1px;
    overflow: hidden;
    clip: rect(0, 0, 0, 0);
    white-space: nowrap;
    border: 0;
  }
</style>

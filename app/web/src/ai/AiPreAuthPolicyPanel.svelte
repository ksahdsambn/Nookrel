<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest } from "../api/client";
  import {
    formatPolicyError,
    formatPolicyReason,
    LOW_RISK_PREAUTH_ACTIONS,
    parseNullablePositiveInt,
    POLICY_CHANNELS,
    policyActionLabel,
    policyChannelLabel,
    policyDecisionLabel,
    policyDecisionLevel,
    preauthStatusLabel,
    SIMULATOR_POLICY_ACTIONS,
    type PolicyAdjudicationRecord,
    type PreAuthorizationRecord,
  } from "./policyHelpers";
  import type { Locale } from "../i18n/index";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  let {
    t,
    locale = "zh-CN",
    projectUid,
    currentUserUid = "",
    canEdit = false,
  }: {
    t: Translator;
    locale?: Locale;
    projectUid: string;
    currentUserUid?: string;
    canEdit?: boolean;
  } = $props();

  let loading = $state(true);
  let creating = $state(false);
  let revokingUid = $state<string | null>(null);
  let simulating = $state(false);
  let errMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  let preauths = $state<PreAuthorizationRecord[]>([]);
  let history = $state<PolicyAdjudicationRecord[]>([]);
  let simResult = $state<PolicyAdjudicationRecord | null>(null);

  // Create form state
  let subjectUid = $state("");
  let subjectKind = $state<"human" | "agent">("human");
  let selectedChannels = $state<string[]>(["builtin_ai"]);
  let selectedActions = $state<string[]>(["record_update"]);
  let scopeKindsText = $state("table_record");
  let maxPerRunText = $state<string | number | null>("5");
  let maxCumulativeText = $state<string | number | null>("10");
  let maxOverwriteText = $state<string | number | null>("");
  let windowSecsText = $state<string | number | null>("86400");
  let expiresSecsText = $state<string | number | null>("86400");
  let allowAutoComplete = $state(false);

  // Simulator form state
  let simSubjectUid = $state("");
  let simChannel = $state("builtin_ai");
  let simAction = $state("record_update");
  let simResourceKind = $state("table_record");
  let simRunKey = $state("sim-run-1");
  let simItemCountText = $state<string | number | null>("2");
  let simOverwriteCountText = $state<string | number | null>("0");
  let simOutboundUrl = $state("");
  let simReserveUsage = $state(false);

  function splitCsv(raw: string): string[] {
    return raw
      .split(/[\n,]+/)
      .map((s) => s.trim())
      .filter((s) => s.length > 0);
  }

  function formatDateTime(ms: number | undefined | null): string {
    if (!ms || !Number.isFinite(ms)) return t("ai.plan.none");
    try {
      return new Intl.DateTimeFormat(locale, {
        dateStyle: "medium",
        timeStyle: "short",
      }).format(new Date(ms));
    } catch {
      return new Date(ms).toISOString();
    }
  }

  function toggleChannel(ch: string): void {
    if (!canEdit) return;
    if (selectedChannels.includes(ch)) {
      selectedChannels = selectedChannels.filter((x) => x !== ch);
    } else {
      selectedChannels = [...selectedChannels, ch];
    }
  }

  function toggleAction(act: string): void {
    if (!canEdit) return;
    if (selectedActions.includes(act)) {
      selectedActions = selectedActions.filter((x) => x !== act);
    } else {
      selectedActions = [...selectedActions, act];
    }
  }

  async function loadAll(): Promise<void> {
    loading = true;
    errMsg = null;
    try {
      const [preRes, histRes] = await Promise.all([
        apiRequest<{ pre_authorizations?: PreAuthorizationRecord[]; preauths?: PreAuthorizationRecord[] }>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/pre-authorizations`,
        ),
        apiRequest<{ adjudications?: PolicyAdjudicationRecord[] }>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/policy/adjudications`,
        ).catch(() => ({ adjudications: [] })),
      ]);
      preauths = preRes.pre_authorizations ?? preRes.preauths ?? [];
      history = histRes.adjudications ?? [];
    } catch (e) {
      errMsg = formatPolicyError(t, e);
    } finally {
      loading = false;
    }
  }

  async function handleCreatePreauth(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!canEdit || creating) return;
    errMsg = null;
    infoMsg = null;

    const maxPerRun = parseNullablePositiveInt(maxPerRunText);
    const maxCumulative = parseNullablePositiveInt(maxCumulativeText);
    const maxOverwrite = parseNullablePositiveInt(maxOverwriteText);
    const windowSecs = parseNullablePositiveInt(windowSecsText);
    const expiresSecs = parseNullablePositiveInt(expiresSecsText);

    if (
      maxPerRun === null ||
      Number.isNaN(maxPerRun) ||
      maxCumulative === null ||
      Number.isNaN(maxCumulative) ||
      maxCumulative < maxPerRun ||
      Number.isNaN(maxOverwrite) ||
      windowSecs === null ||
      Number.isNaN(windowSecs) ||
      windowSecs < 60 ||
      expiresSecs === null ||
      Number.isNaN(expiresSecs) ||
      selectedActions.length === 0 ||
      selectedChannels.length === 0 ||
      !subjectUid.trim()
    ) {
      errMsg = t("ai.preauth.invalid_limits");
      return;
    }

    creating = true;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/pre-authorizations`,
        {
          method: "POST",
          csrf: true,
          body: {
            subject_uid: subjectUid.trim(),
            subject_kind: subjectKind,
            allowed_channels: selectedChannels,
            allowed_actions: selectedActions,
            scope: {
              resource_kinds: splitCsv(scopeKindsText),
              resource_uids: [],
              field_uids: [],
            },
            max_per_run: maxPerRun,
            max_cumulative: maxCumulative,
            max_overwrite_count: maxOverwrite,
            window_secs: windowSecs,
            expires_in_secs: expiresSecs,
            allow_auto_complete: allowAutoComplete,
          },
        },
      );
      infoMsg = t("ai.preauth.created_notice");
      await loadAll();
    } catch (e) {
      errMsg = formatPolicyError(t, e);
    } finally {
      creating = false;
    }
  }

  async function handleRevoke(preauthUid: string): Promise<void> {
    if (!canEdit || revokingUid) return;
    revokingUid = preauthUid;
    errMsg = null;
    infoMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/pre-authorizations/${encodeURIComponent(preauthUid)}/revoke`,
        {
          method: "POST",
          csrf: true,
          body: { reason: "revoked_by_project_admin" },
        },
      );
      infoMsg = t("ai.preauth.revoked_notice");
      await loadAll();
    } catch (e) {
      errMsg = formatPolicyError(t, e);
    } finally {
      revokingUid = null;
    }
  }

  async function handleAdjudicate(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (simulating) return;
    simulating = true;
    errMsg = null;
    infoMsg = null;
    try {
      const itemCount = Math.max(1, Number.parseInt(String(simItemCountText ?? "1"), 10) || 1);
      const overwriteCount = Math.max(
        0,
        Number.parseInt(String(simOverwriteCountText ?? "0"), 10) || 0,
      );
      const res = await apiRequest<{ adjudication: PolicyAdjudicationRecord }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/policy/adjudicate`,
        {
          method: "POST",
          csrf: true,
          body: {
            subject_uid: simSubjectUid.trim() || currentUserUid,
            channel: simChannel,
            action_kind: simAction,
            resource_kind: simResourceKind.trim() || null,
            run_key: simRunKey.trim() || "sim-run-1",
            item_count: itemCount,
            overwrite_count: overwriteCount,
            outbound_url: simOutboundUrl.trim() || null,
            reserve_usage: simReserveUsage,
          },
        },
      );
      simResult = res.adjudication;
      await loadAll();
    } catch (e) {
      errMsg = formatPolicyError(t, e);
    } finally {
      simulating = false;
    }
  }

  $effect(() => {
    if (currentUserUid && !subjectUid) {
      subjectUid = currentUserUid;
    }
    if (currentUserUid && !simSubjectUid) {
      simSubjectUid = currentUserUid;
    }
  });

  onMount(() => {
    if (currentUserUid) {
      subjectUid = currentUserUid;
      simSubjectUid = currentUserUid;
    }
    void loadAll();
  });
</script>

<section class="nk-policy-panel" data-testid="ai-preauth-policy-panel">
  <h3 class="nk-policy-heading">{t("ai.preauth.title")}</h3>
  <p class="nk-muted nk-policy-note" data-testid="policy-precedence-note">
    {t("ai.preauth.precedence_note")}
  </p>

  {#if !canEdit}
    <p class="nk-muted" data-testid="preauth-readonly-notice">
      {t("ai.preauth.readonly_notice")}
    </p>
  {/if}

  {#if errMsg}
    <p class="nk-alert-error" role="alert" data-testid="policy-error-banner">{errMsg}</p>
  {/if}
  {#if infoMsg}
    <p class="nk-alert-success" role="status" data-testid="policy-info-banner">{infoMsg}</p>
  {/if}

  {#if canEdit}
    <form
      class="nk-policy-box"
      onsubmit={handleCreatePreauth}
      data-testid="preauth-create-form"
    >
      <h4 class="nk-policy-subheading">{t("ai.preauth.create_title")}</h4>
      <div class="nk-policy-grid">
        <div class="nk-field">
          <label for="nk-preauth-subject">{t("ai.preauth.subject_uid")}</label>
          <input
            id="nk-preauth-subject"
            class="nk-input"
            type="text"
            data-testid="preauth-subject-uid"
            bind:value={subjectUid}
          />
        </div>
        <div class="nk-field">
          <label for="nk-preauth-kind">{t("ai.preauth.subject_kind")}</label>
          <select
            id="nk-preauth-kind"
            class="nk-input"
            data-testid="preauth-subject-kind"
            bind:value={subjectKind}
          >
            <option value="human">{t("ai.preauth.subject_human")}</option>
            <option value="agent">{t("ai.preauth.subject_agent")}</option>
          </select>
        </div>
        <div class="nk-field">
          <label for="nk-preauth-scope-kinds">{t("ai.preauth.scope_kinds")}</label>
          <input
            id="nk-preauth-scope-kinds"
            class="nk-input"
            type="text"
            data-testid="preauth-scope-kinds"
            bind:value={scopeKindsText}
          />
        </div>
      </div>

      <fieldset class="nk-policy-fieldset">
        <legend>{t("ai.preauth.channels")}</legend>
        <div class="nk-row">
          {#each POLICY_CHANNELS as ch (ch)}
            <label class="nk-policy-check">
              <input
                type="checkbox"
                checked={selectedChannels.includes(ch)}
                data-testid={`preauth-channel-${ch}`}
                onchange={() => toggleChannel(ch)}
              />
              <span>{policyChannelLabel(t, ch)}</span>
            </label>
          {/each}
        </div>
      </fieldset>

      <fieldset class="nk-policy-fieldset">
        <legend>{t("ai.preauth.actions")}</legend>
        <div class="nk-row">
          {#each LOW_RISK_PREAUTH_ACTIONS as act (act)}
            <label class="nk-policy-check">
              <input
                type="checkbox"
                checked={selectedActions.includes(act)}
                data-testid={`preauth-action-${act}`}
                onchange={() => toggleAction(act)}
              />
              <span>{policyActionLabel(t, act)}</span>
            </label>
          {/each}
        </div>
      </fieldset>

      <div class="nk-policy-grid">
        <div class="nk-field">
          <label for="nk-preauth-max-per-run">{t("ai.preauth.max_per_run")}</label>
          <input
            id="nk-preauth-max-per-run"
            class="nk-input"
            type="number"
            min="1"
            data-testid="preauth-max-per-run"
            bind:value={maxPerRunText}
          />
        </div>
        <div class="nk-field">
          <label for="nk-preauth-max-cumulative">{t("ai.preauth.max_cumulative")}</label>
          <input
            id="nk-preauth-max-cumulative"
            class="nk-input"
            type="number"
            min="1"
            data-testid="preauth-max-cumulative"
            bind:value={maxCumulativeText}
          />
        </div>
        <div class="nk-field">
          <label for="nk-preauth-max-overwrite">{t("ai.preauth.max_overwrite")}</label>
          <input
            id="nk-preauth-max-overwrite"
            class="nk-input"
            type="text"
            inputmode="numeric"
            data-testid="preauth-max-overwrite"
            bind:value={maxOverwriteText}
          />
        </div>
        <div class="nk-field">
          <label for="nk-preauth-window-secs">{t("ai.preauth.window_secs")}</label>
          <input
            id="nk-preauth-window-secs"
            class="nk-input"
            type="number"
            min="60"
            data-testid="preauth-window-secs"
            bind:value={windowSecsText}
          />
        </div>
        <div class="nk-field">
          <label for="nk-preauth-expires-secs">{t("ai.preauth.expires_secs")}</label>
          <input
            id="nk-preauth-expires-secs"
            class="nk-input"
            type="number"
            min="60"
            data-testid="preauth-expires-secs"
            bind:value={expiresSecsText}
          />
        </div>
      </div>

      <label class="nk-policy-check">
        <input
          type="checkbox"
          data-testid="preauth-allow-autocomplete"
          bind:checked={allowAutoComplete}
        />
        <span>{t("ai.preauth.allow_auto_complete")}</span>
      </label>

      <div class="nk-row">
        <button
          type="submit"
          class="nk-button nk-button-primary"
          disabled={creating}
          data-testid="preauth-create-btn"
        >
          {creating ? t("ai.preauth.creating") : t("ai.preauth.create_btn")}
        </button>
      </div>
    </form>
  {/if}

  <section class="nk-policy-box" data-testid="preauth-section">
    <h4 class="nk-policy-subheading">{t("ai.preauth.list_title")}</h4>
    {#if loading && preauths.length === 0}
      <p class="nk-muted">{t("system.status.loading")}</p>
    {:else if preauths.length === 0}
      <p class="nk-muted" data-testid="preauth-list-empty">{t("ai.preauth.list_empty")}</p>
    {:else}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div
        class="nk-policy-table-wrap"
        role="region"
        aria-label={t("ai.preauth.list_title")}
        tabindex="0"
      >
        <table class="nk-policy-table" data-testid="preauth-list-table">
          <thead>
            <tr>
              <th scope="col">{t("ai.preauth.col_uid")}</th>
              <th scope="col">{t("ai.preauth.col_subject")}</th>
              <th scope="col">{t("ai.preauth.col_actions")}</th>
              <th scope="col">{t("ai.preauth.col_limits")}</th>
              <th scope="col">{t("ai.preauth.col_status")}</th>
              {#if canEdit}
                <th scope="col">{t("ai.preauth.col_ops")}</th>
              {/if}
            </tr>
          </thead>
          <tbody>
            {#each preauths as p (p.preauth_uid)}
              <tr data-testid={`preauth-row-${p.preauth_uid}`}>
                <td class="nk-policy-mono">{p.preauth_uid}</td>
                <td>
                  <div>{p.subject_uid}</div>
                  <div class="nk-muted">{p.subject_kind}</div>
                </td>
                <td>
                  <div>{p.allowed_actions.map((a) => policyActionLabel(t, a)).join(", ")}</div>
                  <div class="nk-muted">
                    {p.allowed_channels.map((c) => policyChannelLabel(t, c)).join(", ")}
                  </div>
                </td>
                <td>
                  <div>
                    {p.max_per_run} / {p.max_cumulative} /
                    {p.max_overwrite_count === null || p.max_overwrite_count === undefined
                      ? t("ai.preauth.max_overwrite_unset")
                      : String(p.max_overwrite_count)}
                  </div>
                  <div class="nk-muted">{formatDateTime(p.expires_at_ms)}</div>
                </td>
                <td>
                  <span
                    class={`nk-policy-pill nk-policy-preauth-${p.status}`}
                    data-preauth-status={p.status}
                    data-testid={`preauth-status-${p.preauth_uid}`}
                  >
                    {preauthStatusLabel(t, p.status)}
                  </span>
                </td>
                {#if canEdit}
                  <td>
                    {#if p.status === "active"}
                      <button
                        type="button"
                        class="nk-button nk-button-danger"
                        disabled={revokingUid === p.preauth_uid}
                        data-testid={`preauth-revoke-${p.preauth_uid}`}
                        onclick={() => void handleRevoke(p.preauth_uid)}
                      >
                        {t("ai.preauth.revoke_btn")}
                      </button>
                    {/if}
                  </td>
                {/if}
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  </section>

  <form
    class="nk-policy-box"
    onsubmit={handleAdjudicate}
    data-testid="policy-sim-section"
  >
    <h4 class="nk-policy-subheading">{t("ai.policy.sim_title")}</h4>
    <p class="nk-muted nk-policy-note">{t("ai.policy.sim_desc")}</p>
    <div class="nk-policy-grid">
      <div class="nk-field">
        <label for="nk-policy-sim-subject">{t("ai.policy.sim_subject")}</label>
        <input
          id="nk-policy-sim-subject"
          class="nk-input"
          type="text"
          data-testid="policy-sim-subject"
          bind:value={simSubjectUid}
        />
      </div>
      <div class="nk-field">
        <label for="nk-policy-sim-channel">{t("ai.policy.sim_channel")}</label>
        <select
          id="nk-policy-sim-channel"
          class="nk-input"
          data-testid="policy-sim-channel"
          bind:value={simChannel}
        >
          {#each POLICY_CHANNELS as ch (ch)}
            <option value={ch}>{policyChannelLabel(t, ch)}</option>
          {/each}
        </select>
      </div>
      <div class="nk-field">
        <label for="nk-policy-sim-action">{t("ai.policy.sim_action")}</label>
        <select
          id="nk-policy-sim-action"
          class="nk-input"
          data-testid="policy-sim-action"
          bind:value={simAction}
        >
          {#each SIMULATOR_POLICY_ACTIONS as act (act)}
            <option value={act}>{policyActionLabel(t, act)}</option>
          {/each}
        </select>
      </div>
      <div class="nk-field">
        <label for="nk-policy-sim-kind">{t("ai.policy.sim_resource_kind")}</label>
        <input
          id="nk-policy-sim-kind"
          class="nk-input"
          type="text"
          data-testid="policy-sim-resource-kind"
          bind:value={simResourceKind}
        />
      </div>
      <div class="nk-field">
        <label for="nk-policy-sim-run-key">{t("ai.policy.sim_run_key")}</label>
        <input
          id="nk-policy-sim-run-key"
          class="nk-input"
          type="text"
          data-testid="policy-sim-run-key"
          bind:value={simRunKey}
        />
      </div>
      <div class="nk-field">
        <label for="nk-policy-sim-count">{t("ai.policy.sim_item_count")}</label>
        <input
          id="nk-policy-sim-count"
          class="nk-input"
          type="number"
          min="1"
          data-testid="policy-sim-item-count"
          bind:value={simItemCountText}
        />
      </div>
      <div class="nk-field">
        <label for="nk-policy-sim-overwrite">{t("ai.policy.sim_overwrite_count")}</label>
        <input
          id="nk-policy-sim-overwrite"
          class="nk-input"
          type="number"
          min="0"
          data-testid="policy-sim-overwrite-count"
          bind:value={simOverwriteCountText}
        />
      </div>
      <div class="nk-field">
        <label for="nk-policy-sim-outbound">{t("ai.policy.sim_outbound_url")}</label>
        <input
          id="nk-policy-sim-outbound"
          class="nk-input"
          type="text"
          data-testid="policy-sim-outbound-url"
          bind:value={simOutboundUrl}
        />
      </div>
    </div>

    <label class="nk-policy-check">
      <input
        type="checkbox"
        data-testid="policy-sim-reserve-usage"
        bind:checked={simReserveUsage}
      />
      <span>{t("ai.policy.sim_reserve_usage")}</span>
    </label>

    <div class="nk-row">
      <button
        type="submit"
        class="nk-button nk-button-primary"
        disabled={simulating}
        data-testid="policy-sim-run-btn"
      >
        {simulating ? t("ai.policy.sim_running") : t("ai.policy.sim_run_btn")}
      </button>
    </div>

    {#if simResult}
      <div class="nk-policy-result" role="status" data-testid="policy-sim-result">
        <div class="nk-row" style="justify-content: space-between;">
          <strong>{t("ai.policy.sim_result_title")}</strong>
          <span
            class={`nk-policy-pill nk-policy-decision-${simResult.decision}`}
            data-decision={simResult.decision}
            data-level={policyDecisionLevel(simResult.decision)}
            data-testid="policy-sim-decision"
          >
            L{policyDecisionLevel(simResult.decision)} · {policyDecisionLabel(t, simResult.decision)}
          </span>
        </div>
        <p class="nk-policy-note" data-testid="policy-sim-reason">
          <strong>{t("ai.policy.sim_reason")}:</strong>
          {formatPolicyReason(t, simResult.reason_code, simResult.reason)}
        </p>
        {#if simResult.preauth_uid}
          <p class="nk-muted nk-policy-note" data-testid="policy-sim-preauth">
            {t("ai.policy.sim_matched_preauth")}: {simResult.preauth_uid}
          </p>
        {/if}
        <p class="nk-muted nk-policy-note" data-testid="policy-sim-verification">
          {t("ai.policy.sim_verification")}:
          {simResult.verification_required
            ? t("ai.policy.sim_verification_yes")
            : t("ai.policy.sim_verification_no")}
        </p>
        {#if typeof simResult.remaining_per_run === "number" && typeof simResult.remaining_cumulative === "number"}
          <p class="nk-muted nk-policy-note" data-testid="policy-sim-remaining">
            {t("ai.policy.sim_remaining", {
              perRun: simResult.remaining_per_run,
              cumulative: simResult.remaining_cumulative,
            })}
          </p>
        {/if}
      </div>
    {/if}
  </form>

  <section class="nk-policy-box" data-testid="policy-history-section">
    <h4 class="nk-policy-subheading">{t("ai.policy.history_title")}</h4>
    {#if history.length === 0}
      <p class="nk-muted" data-testid="policy-history-empty">{t("ai.policy.history_empty")}</p>
    {:else}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div
        class="nk-policy-table-wrap"
        role="region"
        aria-label={t("ai.policy.history_title")}
        tabindex="0"
      >
        <table class="nk-policy-table" data-testid="policy-history-table">
          <thead>
            <tr>
              <th scope="col">{t("ai.policy.sim_action")}</th>
              <th scope="col">{t("ai.policy.sim_result_title")}</th>
              <th scope="col">{t("ai.policy.sim_reason")}</th>
              <th scope="col">{t("ai.policy.sim_verification")}</th>
            </tr>
          </thead>
          <tbody>
            {#each history.slice(0, 10) as item, idx (item.adjudication_uid ?? `${idx}`)}
              <tr>
                <td>
                  <div>{policyActionLabel(t, item.action_kind ?? "")}</div>
                  <div class="nk-muted">{policyChannelLabel(t, item.channel ?? "")}</div>
                </td>
                <td>
                  <span
                    class={`nk-policy-pill nk-policy-decision-${item.decision}`}
                    data-decision={item.decision}
                  >
                    {policyDecisionLabel(t, item.decision)}
                  </span>
                </td>
                <td>{formatPolicyReason(t, item.reason_code, item.reason)}</td>
                <td>
                  {item.verification_required
                    ? t("ai.policy.sim_verification_yes")
                    : t("ai.policy.sim_verification_no")}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  </section>
</section>

<style>
  .nk-policy-panel {
    margin-top: 1.25rem;
    padding-top: 1rem;
    border-top: 1px solid var(--nk-border, #cbd5e1);
    display: flex;
    flex-direction: column;
    gap: 0.85rem;
  }

  .nk-policy-heading {
    margin: 0;
    font-size: 1.05rem;
  }

  .nk-policy-subheading {
    margin: 0 0 0.45rem 0;
    font-size: 0.95rem;
  }

  .nk-policy-note {
    margin: 0;
    font-size: 0.86rem;
  }

  .nk-policy-box {
    background: var(--nk-bg, #f8fafc);
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: 6px;
    padding: 0.75rem;
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .nk-policy-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(12rem, 1fr));
    gap: 0.55rem;
  }

  .nk-policy-grid .nk-field {
    margin-bottom: 0;
  }

  .nk-policy-fieldset {
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: 6px;
    padding: 0.55rem 0.65rem;
    margin: 0;
  }

  .nk-policy-fieldset legend {
    font-weight: 600;
    font-size: 0.86rem;
  }

  .nk-policy-check {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    font-size: 0.86rem;
  }

  .nk-policy-table-wrap {
    overflow-x: auto;
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: 6px;
    background: var(--nk-surface, #ffffff);
  }

  .nk-policy-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.84rem;
  }

  .nk-policy-table th,
  .nk-policy-table td {
    text-align: left;
    vertical-align: top;
    padding: 0.5rem 0.55rem;
    border-bottom: 1px solid var(--nk-border, #cbd5e1);
  }

  .nk-policy-table thead th {
    background: var(--nk-bg, #f8fafc);
    color: var(--nk-text, #0f172a);
    font-weight: 600;
  }

  .nk-policy-mono {
    font-family: var(--nk-font-mono, monospace);
    font-size: 0.8rem;
    word-break: break-all;
  }

  .nk-policy-pill {
    display: inline-block;
    padding: 0.15rem 0.5rem;
    border-radius: 999px;
    font-size: 0.78rem;
    font-weight: 600;
    white-space: nowrap;
  }

  .nk-policy-preauth-active,
  .nk-policy-decision-auto_commit_pre_authorized {
    background: var(--nk-success-bg, #f0fdf4);
    color: var(--nk-success, #166534);
    border: 1px solid #bbf7d0;
  }

  .nk-policy-preauth-revoked,
  .nk-policy-decision-forbidden {
    background: var(--nk-danger-bg, #fef2f2);
    color: var(--nk-danger, #b91c1c);
    border: 1px solid #fecaca;
  }

  .nk-policy-preauth-expired,
  .nk-policy-decision-per_action_manual_confirm {
    background: #fffbeb;
    color: #92400e;
    border: 1px solid #f59e0b;
  }

  .nk-policy-decision-default_preview {
    background: #eff6ff;
    color: #1e40af;
    border: 1px solid #bfdbfe;
  }

  .nk-policy-result {
    background: var(--nk-surface, #ffffff);
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: 6px;
    padding: 0.65rem;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }
</style>

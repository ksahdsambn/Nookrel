<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest } from "../api/client";
  import type { Translator } from "../contracts/types";
  import Icon from "../ui/Icon.svelte";
  import { liquidGlass } from "../ui/liquidGlass";
  import {
    approvalStatusLabel,
    canRevokeApproval,
    formatApprovalError,
    isApprovalConflictLikeError,
    selectLatestApproval,
    type ApprovalRecordSummary,
  } from "./approvalHelpers";
  import {
    formatRunError,
    selectLatestRun,
    type AiRunDetail,
  } from "./executionHelpers";
  import {
    formatPolicyReason,
    inferPlanPolicyPreview,
    policyDecisionLabel,
    type PolicyAdjudicationRecord,
  } from "./policyHelpers";
  import type { Locale } from "../i18n/index";

  type RunStatusDrawerComponent = typeof import("./AiRunStatusDrawer.svelte").default;

  export interface ChangePlanImpactSummary {
    active_items_count: number;
    canceled_items_count: number;
    broken_dependency_count: number;
    total_amount: number | string;
    estimated_tokens: number;
    valid_for_approval: boolean;
  }

  export interface ChangePlanConflictItem {
    resource_kind: string;
    resource_uid: string;
    expected_version: string | number;
    current_version: string | number | null;
    changed_fields?: string[];
  }

  export interface ChangePlanConflictDetails {
    conflicts?: ChangePlanConflictItem[];
    recovery_options?: string[];
  }

  export interface ChangePlanDetail {
    plan_uid: string;
    project_uid: string;
    initiator_uid: string;
    executor_uid: string;
    channel: string;
    title: string;
    status: string;
    scope: unknown;
    input_versions: unknown;
    target_versions: unknown;
    impact_summary: ChangePlanImpactSummary;
    conflict_details?: ChangePlanConflictDetails | null;
    has_conflicts?: boolean;
    is_expired?: boolean;
    stale_reason?: string | null;
    plan_hash: string;
    expires_at_ms: number;
  }

  export interface ChangePlanDiffFieldObj {
    field?: string;
    name?: string;
    before?: unknown;
    after?: unknown;
  }

  export interface ChangePlanItem {
    item_uid: string;
    seq_no: number;
    resource_kind: string;
    resource_uid: string | null;
    action_kind: string;
    risk_level: string;
    selected: boolean;
    item_status: string;
    depends_on?: string[];
    expected_version?: string | number | null;
    before?: unknown;
    after?: unknown;
    diff_fields?: Array<string | ChangePlanDiffFieldObj> | Record<string, unknown>;
    impact?: unknown;
  }

  export interface ChangePlanItemsPage {
    items: ChangePlanItem[];
    total: number;
    page: number;
    limit: number;
    has_more: boolean;
  }

  export type ChangePlanApproval = ApprovalRecordSummary & {
    conflicts?: ChangePlanConflictItem[];
  };

  interface NormalizedDiffEntry {
    field: string;
    before: string;
    after: string;
  }

  const DEFAULT_PAGE_LIMIT = 2;
  const STANDARD_RESOURCE_KINDS = [
    "table_record",
    "record",
    "task",
    "doc",
    "workbook",
    "file",
  ] as const;

  let {
    t,
    locale,
    projectUid,
    initialPlanUid = null,
    onClose,
  }: {
    t: Translator;
    locale: Locale;
    projectUid: string | null;
    initialPlanUid?: string | null | undefined;
    onClose: () => void;
  } = $props();

  let planUidInput = $state("");
  let plan = $state<ChangePlanDetail | null>(null);
  let approval = $state<ChangePlanApproval | null>(null);
  let latestRun = $state<AiRunDetail | null>(null);
  let runDrawerOpen = $state(false);
  let RunStatusDrawerComp = $state<RunStatusDrawerComponent | null>(null);
  let executingRun = $state(false);
  let policyPreview = $state<PolicyAdjudicationRecord | null>(null);
  let items = $state<ChangePlanItem[]>([]);
  let itemsTotal = $state(0);
  let currentPage = $state(1);
  const pageLimit = DEFAULT_PAGE_LIMIT;
  let hasMore = $state(false);

  let filterStatus = $state("");
  let filterKind = $state("");
  let filterQuery = $state("");
  let observedKinds = $state<string[]>([]);

  let loadingPlan = $state(false);
  let loadingItems = $state(false);
  let togglingItemUid = $state<string | null>(null);
  let repreviewing = $state(false);
  let submitting = $state(false);
  let decidingAction = $state<"approve" | "reject" | "revoke" | null>(null);
  let decisionReason = $state("");
  let exporting = $state(false);

  let errMsg = $state<string | null>(null);
  let statusNotice = $state<string | null>(null);
  let keepCopyNotice = $state(false);
  let exportNotice = $state<string | null>(null);
  let conflictOverride = $state(false);

  let lastLoadedInitialUid = $state<string | null>(null);
  let itemsRequestSeq = 0;

  const effectiveProjectUid = $derived(plan?.project_uid || projectUid || "");

  const conflictList = $derived.by((): ChangePlanConflictItem[] => {
    const raw = plan?.conflict_details?.conflicts;
    if (Array.isArray(raw) && raw.length > 0) return raw;
    if (approval?.status === "pending" && Array.isArray(approval.conflicts)) {
      return approval.conflicts;
    }
    return [];
  });

  const hasConflict = $derived.by((): boolean => {
    if (!plan) return false;
    const pendingApprovalIssue =
      approval?.status === "pending" &&
      (Boolean(approval.has_conflicts) ||
        Boolean(approval.is_expired) ||
        Boolean(approval.plan_changed));
    return (
      conflictOverride ||
      plan.status === "stale" ||
      plan.status === "expired" ||
      Boolean(plan.has_conflicts) ||
      Boolean(plan.is_expired) ||
      pendingApprovalIssue ||
      conflictList.length > 0
    );
  });

  const totalPages = $derived(Math.max(1, Math.ceil(itemsTotal / Math.max(1, pageLimit))));

  const kindFilterOptions = $derived.by((): string[] => {
    const set = new Set<string>(STANDARD_RESOURCE_KINDS);
    for (const k of observedKinds) {
      if (k) set.add(k);
    }
    return Array.from(set);
  });

  const isSubmitDisabled = $derived.by((): boolean => {
    if (!plan) return true;
    if (submitting || loadingPlan || repreviewing || decidingAction !== null) return true;
    if (!plan.impact_summary.valid_for_approval) return true;
    if (
      plan.status === "invalid" ||
      plan.status === "stale" ||
      plan.status === "expired" ||
      plan.status === "pending_approval" ||
      plan.status === "submitted" ||
      plan.status === "approved" ||
      plan.status === "rejected" ||
      plan.status === "revoked" ||
      plan.status === "consumed" ||
      plan.status === "canceled"
    ) {
      return true;
    }
    return hasConflict;
  });

  function formatError(e: unknown): string {
    if (
      e &&
      typeof e === "object" &&
      "message" in e &&
      typeof (e as { message: unknown }).message === "string"
    ) {
      return (e as { message: string }).message;
    }
    return e instanceof Error ? e.message : String(e);
  }

  function isConflictError(e: unknown): boolean {
    if (!e || typeof e !== "object") return false;
    const obj = e as { status?: unknown; code?: unknown };
    return (
      obj.code === "VERSION_CONFLICT" ||
      obj.code === "PLAN_EXPIRED" ||
      obj.code === "PLAN_CONFLICT" ||
      obj.code === "STALE_PLAN" ||
      (obj.status === 409 && obj.code !== "PLAN_INVALID")
    );
  }

  function formatScalar(val: unknown): string {
    if (val === null || val === undefined || val === "") {
      return t("ai.plan.none");
    }
    if (typeof val === "string" || typeof val === "number" || typeof val === "boolean") {
      return String(val);
    }
    try {
      return JSON.stringify(val);
    } catch {
      return String(val);
    }
  }

  function formatStructuredValue(val: unknown): string {
    if (val === null || val === undefined || val === "") {
      return t("ai.plan.none");
    }
    if (typeof val === "string" || typeof val === "number" || typeof val === "boolean") {
      return String(val);
    }
    if (Array.isArray(val)) {
      if (val.length === 0) return t("ai.plan.none");
      return val.map((v) => formatScalar(v)).join(", ");
    }
    if (typeof val === "object") {
      const entries = Object.entries(val as Record<string, unknown>);
      if (entries.length === 0) return t("ai.plan.none");
      return entries.map(([k, v]) => `${k}: ${formatScalar(v)}`).join(", ");
    }
    return String(val);
  }

  function formatAmount(amount: number | string): string {
    if (typeof amount === "string") {
      const trimmed = amount.trim();
      return trimmed.length > 0 ? trimmed : "0";
    }
    if (Number.isFinite(amount)) {
      return String(amount);
    }
    return "0";
  }

  function formatExpiresAt(ms: number): string {
    if (!Number.isFinite(ms) || ms <= 0) {
      return t("ai.plan.none");
    }
    try {
      return new Intl.DateTimeFormat(locale, {
        dateStyle: "medium",
        timeStyle: "short",
      }).format(new Date(ms));
    } catch {
      return new Date(ms).toISOString();
    }
  }

  function planStatusLabel(status: string): string {
    switch (status) {
      case "draft":
        return t("ai.plan.status.draft");
      case "previewed":
        return t("ai.plan.status.previewed");
      case "pending_approval":
        return t("ai.plan.status.pending_approval");
      case "submitted":
        return t("ai.plan.status.submitted");
      case "stale":
        return t("ai.plan.status.stale");
      case "invalid":
        return t("ai.plan.status.invalid");
      case "approved":
        return t("ai.plan.status.approved");
      case "rejected":
        return t("ai.plan.status.rejected");
      case "revoked":
        return t("ai.plan.status.revoked");
      case "expired":
        return t("ai.plan.status.expired");
      case "superseded":
        return t("ai.plan.status.superseded");
      case "consumed":
        return t("ai.plan.status.consumed");
      case "canceled":
        return t("ai.plan.status.canceled");
      default:
        return status;
    }
  }

  function itemStatusLabel(status: string): string {
    switch (status) {
      case "active":
        return t("ai.plan.item_status.active");
      case "canceled":
        return t("ai.plan.item_status.canceled");
      case "dependency_broken":
        return t("ai.plan.item_status.dependency_broken");
      default:
        return status;
    }
  }

  function resourceKindLabel(kind: string): string {
    switch (kind) {
      case "table_record":
        return t("ai.plan.kind.table_record");
      case "record":
        return t("ai.plan.kind.record");
      case "task":
        return t("ai.plan.kind.task");
      case "doc":
        return t("ai.plan.kind.doc");
      case "workbook":
        return t("ai.plan.kind.workbook");
      case "file":
        return t("ai.plan.kind.file");
      default:
        return kind;
    }
  }

  function actionKindLabel(action: string): string {
    switch (action) {
      case "create":
        return t("ai.plan.action.create");
      case "update":
        return t("ai.plan.action.update");
      case "delete":
        return t("ai.plan.action.delete");
      default:
        return action;
    }
  }

  function riskLevelLabel(risk: string): string {
    switch (risk) {
      case "low":
        return t("ai.plan.risk.low");
      case "normal":
      case "medium":
        return t("ai.plan.risk.medium");
      case "high":
        return t("ai.plan.risk.high");
      case "critical":
        return t("ai.plan.risk.critical");
      default:
        return risk;
    }
  }

  function asRecord(val: unknown): Record<string, unknown> | null {
    if (val && typeof val === "object" && !Array.isArray(val)) {
      return val as Record<string, unknown>;
    }
    return null;
  }

  function normalizeDiffEntries(item: ChangePlanItem): NormalizedDiffEntry[] {
    const beforeObj = asRecord(item.before);
    const afterObj = asRecord(item.after);
    const entries: NormalizedDiffEntry[] = [];

    if (Array.isArray(item.diff_fields) && item.diff_fields.length > 0) {
      for (const df of item.diff_fields) {
        if (typeof df === "string") {
          entries.push({
            field: df,
            before: formatScalar(beforeObj ? beforeObj[df] : undefined),
            after: formatScalar(afterObj ? afterObj[df] : undefined),
          });
        } else if (df && typeof df === "object") {
          const fieldName = df.field ?? df.name ?? "";
          const beforeVal =
            "before" in df ? df.before : beforeObj && fieldName ? beforeObj[fieldName] : undefined;
          const afterVal =
            "after" in df ? df.after : afterObj && fieldName ? afterObj[fieldName] : undefined;
          entries.push({
            field: fieldName || t("ai.plan.none"),
            before: formatScalar(beforeVal),
            after: formatScalar(afterVal),
          });
        }
      }
      return entries;
    }

    const diffMap = asRecord(item.diff_fields);
    if (diffMap) {
      for (const [k, v] of Object.entries(diffMap)) {
        const pair = asRecord(v);
        if (pair && ("before" in pair || "after" in pair)) {
          entries.push({
            field: k,
            before: formatScalar(pair.before),
            after: formatScalar(pair.after),
          });
        } else {
          entries.push({
            field: k,
            before: formatScalar(beforeObj ? beforeObj[k] : undefined),
            after: formatScalar(v),
          });
        }
      }
      if (entries.length > 0) return entries;
    }

    const allKeys = new Set<string>([
      ...(beforeObj ? Object.keys(beforeObj) : []),
      ...(afterObj ? Object.keys(afterObj) : []),
    ]);
    for (const k of allKeys) {
      const b = beforeObj ? beforeObj[k] : undefined;
      const a = afterObj ? afterObj[k] : undefined;
      if (JSON.stringify(b) !== JSON.stringify(a)) {
        entries.push({
          field: k,
          before: formatScalar(b),
          after: formatScalar(a),
        });
      }
    }
    return entries;
  }

  function recordObservedKinds(list: ChangePlanItem[]): void {
    const next = new Set(observedKinds);
    let changed = false;
    for (const it of list) {
      if (it.resource_kind && !next.has(it.resource_kind)) {
        next.add(it.resource_kind);
        changed = true;
      }
    }
    if (changed) {
      observedKinds = Array.from(next);
    }
  }

  async function loadItems(targetPlanUid: string, targetProjectUid: string, page: number): Promise<void> {
    if (!targetPlanUid || !targetProjectUid) return;
    const seq = ++itemsRequestSeq;
    loadingItems = true;
    try {
      const params = new URLSearchParams();
      params.set("status", filterStatus);
      params.set("resource_kind", filterKind);
      params.set("q", filterQuery.trim());
      params.set("page", String(page));
      params.set("limit", String(pageLimit));
      const res = await apiRequest<ChangePlanItemsPage>(
        `/api/v1/projects/${encodeURIComponent(targetProjectUid)}/ai/change-plans/${encodeURIComponent(targetPlanUid)}/items?${params.toString()}`,
      );
      if (seq !== itemsRequestSeq) return;
      items = res.items ?? [];
      itemsTotal = typeof res.total === "number" ? res.total : items.length;
      currentPage = typeof res.page === "number" && res.page > 0 ? res.page : page;
      hasMore = Boolean(res.has_more);
      recordObservedKinds(items);
    } catch (e) {
      if (seq !== itemsRequestSeq) return;
      errMsg = formatError(e);
    } finally {
      if (seq === itemsRequestSeq) {
        loadingItems = false;
      }
    }
  }

  async function loadPolicyPreview(targetPlan: ChangePlanDetail, targetProjectUid: string): Promise<void> {
    if (!targetPlan.plan_uid || !targetProjectUid) {
      policyPreview = null;
      return;
    }
    try {
      const previewInput = inferPlanPolicyPreview(
        items,
        targetPlan.impact_summary.active_items_count,
      );
      const res = await apiRequest<{ adjudication: PolicyAdjudicationRecord }>(
        `/api/v1/projects/${encodeURIComponent(targetProjectUid)}/ai/policy/adjudicate`,
        {
          method: "POST",
          csrf: true,
          body: {
            subject_uid: targetPlan.executor_uid || targetPlan.initiator_uid,
            channel: targetPlan.channel || "builtin_ai",
            action_kind: previewInput.action_kind,
            resource_kind: previewInput.resource_kind,
            run_key: targetPlan.plan_uid,
            item_count: previewInput.item_count,
            overwrite_count: previewInput.overwrite_count,
            reserve_usage: false,
          },
        },
      );
      policyPreview = res.adjudication;
    } catch {
      policyPreview = null;
    }
  }

  async function ensureRunDrawerLoaded(): Promise<void> {
    if (!RunStatusDrawerComp) {
      const m = await import("./AiRunStatusDrawer.svelte");
      RunStatusDrawerComp = m.default;
    }
  }

  async function loadLatestRun(targetPlanUid: string, targetProjectUid: string): Promise<void> {
    if (!targetPlanUid || !targetProjectUid) {
      latestRun = null;
      return;
    }
    try {
      const res = await apiRequest<{ runs: AiRunDetail[] }>(
        `/api/v1/projects/${encodeURIComponent(targetProjectUid)}/ai/runs?plan_uid=${encodeURIComponent(targetPlanUid)}`,
      );
      latestRun = selectLatestRun(res.runs ?? []);
    } catch {
      latestRun = null;
    }
  }

  async function handleExecuteApprovedPlan(): Promise<void> {
    if (!plan || !approval || !effectiveProjectUid || executingRun) return;
    executingRun = true;
    errMsg = null;
    statusNotice = null;
    try {
      const idemKey = `exec-${approval.approval_uid}`;
      const res = await apiRequest<{ run: AiRunDetail }>(
        `/api/v1/projects/${encodeURIComponent(effectiveProjectUid)}/ai/runs`,
        {
          method: "POST",
          csrf: true,
          idempotencyKey: idemKey,
          body: {
            plan_uid: plan.plan_uid,
            approval_uid: approval.approval_uid,
            idempotency_key: idemKey,
          },
        },
      );
      latestRun = res.run;
      runDrawerOpen = true;
      await ensureRunDrawerLoaded();
      statusNotice = t("ai.run.executed_notice");
      await loadPlan(plan.plan_uid, currentPage, true);
    } catch (e) {
      errMsg = formatRunError(t, e);
    } finally {
      executingRun = false;
    }
  }

  function handleOpenLatestRun(): void {
    runDrawerOpen = true;
    void ensureRunDrawerLoaded();
  }

  async function loadLatestApproval(targetPlanUid: string, targetProjectUid: string): Promise<void> {
    if (!targetPlanUid || !targetProjectUid) {
      approval = null;
      return;
    }
    try {
      const res = await apiRequest<{ approvals: ChangePlanApproval[] }>(
        `/api/v1/projects/${encodeURIComponent(targetProjectUid)}/ai/approvals?plan_uid=${encodeURIComponent(targetPlanUid)}`,
      );
      approval = selectLatestApproval(res.approvals ?? []);
    } catch {
      approval = null;
    }
  }

  async function loadPlan(targetPlanUid: string, page = 1, preserveNotice = false): Promise<void> {
    const puid = projectUid || plan?.project_uid || "";
    const trimmedUid = targetPlanUid.trim();
    if (!trimmedUid || !puid) return;
    loadingPlan = true;
    if (!preserveNotice) {
      errMsg = null;
      statusNotice = null;
      keepCopyNotice = false;
      exportNotice = null;
    }
    try {
      const res = await apiRequest<{ plan: ChangePlanDetail }>(
        `/api/v1/projects/${encodeURIComponent(puid)}/ai/change-plans/${encodeURIComponent(trimmedUid)}`,
      );
      plan = res.plan;
      planUidInput = res.plan.plan_uid;
      if (
        res.plan.status !== "stale" &&
        res.plan.status !== "expired" &&
        !res.plan.has_conflicts &&
        !res.plan.is_expired &&
        !(res.plan.conflict_details?.conflicts?.length)
      ) {
        conflictOverride = false;
      }
      const resolvedPuid = res.plan.project_uid || puid;
      await Promise.all([
        loadItems(res.plan.plan_uid, resolvedPuid, page),
        loadLatestApproval(res.plan.plan_uid, resolvedPuid),
        loadLatestRun(res.plan.plan_uid, resolvedPuid),
      ]);
      void loadPolicyPreview(res.plan, resolvedPuid);
    } catch (e) {
      errMsg = formatError(e);
    } finally {
      loadingPlan = false;
    }
  }

  function handleLoadPlanSubmit(ev: SubmitEvent): void {
    ev.preventDefault();
    if (!planUidInput.trim()) return;
    conflictOverride = false;
    void loadPlan(planUidInput.trim(), 1);
  }

  async function handleReload(): Promise<void> {
    if (!plan) return;
    errMsg = null;
    keepCopyNotice = false;
    exportNotice = null;
    await loadPlan(plan.plan_uid, currentPage, true);
    statusNotice = t("ai.plan.reload_done");
  }

  async function handleKeepCopy(): Promise<void> {
    if (!plan) return;
    const snapshot = JSON.stringify(
      {
        captured_at: new Date().toISOString(),
        plan,
        visible_items: items,
      },
      null,
      2,
    );
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(snapshot);
      }
    } catch {
      // Headless or restricted clipboard environments still preserve local notice cleanly.
    }
    keepCopyNotice = true;
    statusNotice = null;
  }

  async function handleRepreview(): Promise<void> {
    if (!plan || !effectiveProjectUid || repreviewing) return;
    repreviewing = true;
    errMsg = null;
    statusNotice = null;
    keepCopyNotice = false;
    try {
      const res = await apiRequest<{ plan: ChangePlanDetail }>(
        `/api/v1/projects/${encodeURIComponent(effectiveProjectUid)}/ai/change-plans/${encodeURIComponent(plan.plan_uid)}/repreview`,
        { method: "POST", csrf: true, body: {} },
      );
      plan = res.plan;
      conflictOverride = false;
      statusNotice = t("ai.plan.repreview_done");
      const resolvedPuid = res.plan.project_uid || effectiveProjectUid;
      await Promise.all([
        loadItems(res.plan.plan_uid, resolvedPuid, 1),
        loadLatestApproval(res.plan.plan_uid, resolvedPuid),
      ]);
    } catch (e) {
      errMsg = formatError(e);
    } finally {
      repreviewing = false;
    }
  }

  async function handleToggleItem(item: ChangePlanItem): Promise<void> {
    if (
      !plan ||
      !effectiveProjectUid ||
      togglingItemUid ||
      (plan.status !== "draft" && plan.status !== "invalid")
    ) {
      return;
    }
    togglingItemUid = item.item_uid;
    errMsg = null;
    statusNotice = null;
    try {
      const nextSelected = !item.selected;
      const res = await apiRequest<{ plan: ChangePlanDetail; items?: ChangePlanItem[] }>(
        `/api/v1/projects/${encodeURIComponent(effectiveProjectUid)}/ai/change-plans/${encodeURIComponent(plan.plan_uid)}/items`,
        {
          method: "PATCH",
          csrf: true,
          body: {
            toggles: [{ item_uid: item.item_uid, selected: nextSelected }],
          },
        },
      );
      plan = res.plan;
      await loadItems(plan.plan_uid, plan.project_uid || effectiveProjectUid, currentPage);
    } catch (e) {
      errMsg = formatError(e);
    } finally {
      togglingItemUid = null;
    }
  }

  function handleFilterStatusChange(ev: Event): void {
    filterStatus = (ev.currentTarget as HTMLSelectElement).value;
    if (plan && effectiveProjectUid) {
      void loadItems(plan.plan_uid, effectiveProjectUid, 1);
    }
  }

  function handleFilterKindChange(ev: Event): void {
    filterKind = (ev.currentTarget as HTMLSelectElement).value;
    if (plan && effectiveProjectUid) {
      void loadItems(plan.plan_uid, effectiveProjectUid, 1);
    }
  }

  function handleFilterQueryInput(ev: Event): void {
    filterQuery = (ev.currentTarget as HTMLInputElement).value;
    if (plan && effectiveProjectUid) {
      void loadItems(plan.plan_uid, effectiveProjectUid, 1);
    }
  }

  function handleFilterSubmit(ev: SubmitEvent): void {
    ev.preventDefault();
    if (plan && effectiveProjectUid) {
      void loadItems(plan.plan_uid, effectiveProjectUid, 1);
    }
  }

  function handlePrevPage(): void {
    if (!plan || !effectiveProjectUid || currentPage <= 1 || loadingItems) return;
    void loadItems(plan.plan_uid, effectiveProjectUid, currentPage - 1);
  }

  function handleNextPage(): void {
    if (!plan || !effectiveProjectUid || !hasMore || loadingItems) return;
    void loadItems(plan.plan_uid, effectiveProjectUid, currentPage + 1);
  }

  async function handleExportCsv(): Promise<void> {
    if (!plan || !effectiveProjectUid || exporting) return;
    exporting = true;
    errMsg = null;
    exportNotice = null;
    try {
      const url = `/api/v1/projects/${encodeURIComponent(effectiveProjectUid)}/ai/change-plans/${encodeURIComponent(plan.plan_uid)}/export?format=csv&locale=${encodeURIComponent(locale)}`;
      const resp = await fetch(url, { method: "GET", credentials: "same-origin" });
      const csvText = await resp.text();
      if (!resp.ok) {
        throw new Error(csvText || resp.statusText);
      }
      if (typeof document !== "undefined" && typeof URL.createObjectURL === "function") {
        const blob = new Blob([csvText], { type: "text/csv;charset=utf-8" });
        const href = URL.createObjectURL(blob);
        const link = document.createElement("a");
        link.href = href;
        link.download = `change-plan-${plan.plan_uid}.csv`;
        document.body.appendChild(link);
        link.click();
        link.remove();
        URL.revokeObjectURL(href);
      }
      exportNotice = t("ai.plan.export_ready");
    } catch (e) {
      errMsg = formatError(e);
    } finally {
      exporting = false;
    }
  }

  async function handleSubmitForApproval(): Promise<void> {
    if (!plan || !effectiveProjectUid || isSubmitDisabled) return;
    submitting = true;
    errMsg = null;
    statusNotice = null;
    keepCopyNotice = false;
    try {
      const res = await apiRequest<{ plan: ChangePlanDetail; approval?: ChangePlanApproval }>(
        `/api/v1/projects/${encodeURIComponent(effectiveProjectUid)}/ai/change-plans/${encodeURIComponent(plan.plan_uid)}/submit-for-approval`,
        { method: "POST", csrf: true, body: {} },
      );
      plan = res.plan;
      conflictOverride = false;
      decisionReason = "";
      if (res.approval) {
        approval = res.approval;
      } else {
        await loadLatestApproval(res.plan.plan_uid, res.plan.project_uid || effectiveProjectUid);
      }
      statusNotice = t("ai.plan.submit_ok");
    } catch (e) {
      if (isConflictError(e)) {
        conflictOverride = true;
        await loadPlan(plan.plan_uid, currentPage, true);
      } else {
        errMsg = formatApprovalError(t, e);
      }
    } finally {
      submitting = false;
    }
  }

  async function handleApprove(): Promise<void> {
    if (!plan || !approval || !effectiveProjectUid || decidingAction !== null) return;
    decidingAction = "approve";
    errMsg = null;
    statusNotice = null;
    keepCopyNotice = false;
    try {
      const body: Record<string, string> = {
        expected_plan_hash: approval.bound_plan_hash,
      };
      if (decisionReason.trim()) {
        body.note = decisionReason.trim();
      }
      const res = await apiRequest<{ approval: ChangePlanApproval }>(
        `/api/v1/projects/${encodeURIComponent(effectiveProjectUid)}/ai/approvals/${encodeURIComponent(approval.approval_uid)}/approve`,
        { method: "POST", csrf: true, body },
      );
      approval = res.approval;
      conflictOverride = false;
      decisionReason = "";
      statusNotice = t("ai.approval.approve_ok");
      await loadPlan(plan.plan_uid, currentPage, true);
    } catch (e) {
      errMsg = formatApprovalError(t, e);
      if (isApprovalConflictLikeError(e) || isConflictError(e)) {
        conflictOverride = true;
      }
      await loadPlan(plan.plan_uid, currentPage, true);
    } finally {
      decidingAction = null;
    }
  }

  async function handleReject(): Promise<void> {
    if (!plan || !approval || !effectiveProjectUid || decidingAction !== null) return;
    decidingAction = "reject";
    errMsg = null;
    statusNotice = null;
    try {
      const body: Record<string, string> = {};
      if (decisionReason.trim()) {
        body.reason = decisionReason.trim();
      }
      const res = await apiRequest<{ approval: ChangePlanApproval }>(
        `/api/v1/projects/${encodeURIComponent(effectiveProjectUid)}/ai/approvals/${encodeURIComponent(approval.approval_uid)}/reject`,
        { method: "POST", csrf: true, body },
      );
      approval = res.approval;
      decisionReason = "";
      statusNotice = t("ai.approval.reject_ok");
      await loadPlan(plan.plan_uid, currentPage, true);
    } catch (e) {
      errMsg = formatApprovalError(t, e);
    } finally {
      decidingAction = null;
    }
  }

  async function handleRevoke(): Promise<void> {
    if (!plan || !approval || !effectiveProjectUid || decidingAction !== null) return;
    decidingAction = "revoke";
    errMsg = null;
    statusNotice = null;
    try {
      const body: Record<string, string> = {};
      if (decisionReason.trim()) {
        body.reason = decisionReason.trim();
      }
      const res = await apiRequest<{ approval: ChangePlanApproval }>(
        `/api/v1/projects/${encodeURIComponent(effectiveProjectUid)}/ai/approvals/${encodeURIComponent(approval.approval_uid)}/revoke`,
        { method: "POST", csrf: true, body },
      );
      approval = res.approval;
      decisionReason = "";
      statusNotice = t("ai.approval.revoke_ok");
      await loadPlan(plan.plan_uid, currentPage, true);
    } catch (e) {
      errMsg = formatApprovalError(t, e);
    } finally {
      decidingAction = null;
    }
  }

  function handleClose(): void {
    onClose();
  }

  function formatConflictSummary(c: ChangePlanConflictItem): string {
    return t("ai.plan.conflict_item", {
      kind: resourceKindLabel(c.resource_kind),
      uid: c.resource_uid,
      expected: String(c.expected_version),
      current: String(c.current_version ?? t("ai.plan.none")),
    });
  }

  $effect(() => {
    const nextUid = initialPlanUid?.trim() ?? null;
    if (nextUid && nextUid !== lastLoadedInitialUid && projectUid) {
      lastLoadedInitialUid = nextUid;
      planUidInput = nextUid;
      conflictOverride = false;
      void loadPlan(nextUid, 1);
    }
  });

  onMount(() => {
    const fromProp = initialPlanUid?.trim() ?? "";
    const fromQuery =
      typeof window !== "undefined"
        ? (new URLSearchParams(window.location.search).get("plan")?.trim() ?? "")
        : "";
    const target = fromProp || fromQuery;
    if (target && target !== lastLoadedInitialUid && projectUid) {
      lastLoadedInitialUid = target;
      planUidInput = target;
      void loadPlan(target, 1);
    }
  });
</script>

<section
  class="nk-plan-drawer liquid-glass liquid-glass--modal nk-materialize"
  use:liquidGlass
  aria-label={t("ai.plan.title")}
  data-testid="ai-change-plan-drawer"
>
  <div class="nk-plan-header">
    <div class="nk-plan-brand">
      <span class="nk-plan-medallion" aria-hidden="true">
        <Icon name="layers" size={16} />
      </span>
      <h2 class="nk-plan-title">{t("ai.plan.title")}</h2>
    </div>
    <div class="nk-row nk-plan-header-actions">
      {#if plan}
        <button
          type="button"
          class="nk-button nk-plan-icon-pill"
          disabled={loadingPlan}
          aria-label={t("ai.plan.refresh")}
          title={t("ai.plan.refresh")}
          data-testid="plan-refresh-btn"
          onclick={() => void handleReload()}
        >
          <Icon name="refresh" size={13} />
          <span>{t("ai.plan.refresh")}</span>
        </button>
      {/if}
      <button
        type="button"
        class="nk-plan-close-btn"
        aria-label={t("ai.plan.close")}
        title={t("ai.plan.close")}
        data-testid="plan-close-btn"
        onclick={handleClose}
      >
        <Icon name="close" size={15} />
      </button>
    </div>
  </div>

  <p class="nk-muted nk-plan-readonly-note">{t("ai.plan.preview_readonly_note")}</p>

  <form class="nk-plan-loader" onsubmit={handleLoadPlanSubmit}>
    <div class="nk-field nk-plan-loader-field">
      <label for="nk-plan-uid-input">{t("ai.plan.uid_label")}</label>
      <input
        id="nk-plan-uid-input"
        class="nk-input"
        type="text"
        placeholder={t("ai.plan.uid_placeholder")}
        data-testid="plan-uid-input"
        bind:value={planUidInput}
      />
    </div>
    <button
      type="submit"
      class="nk-button"
      disabled={loadingPlan || !planUidInput.trim() || !projectUid}
      data-testid="plan-load-btn"
    >
      {t("ai.plan.load_btn")}
    </button>
  </form>

  {#if errMsg}
    <p class="nk-alert-error" role="alert" data-testid="plan-error-banner">{errMsg}</p>
  {/if}

  {#if statusNotice}
    <p class="nk-alert-success" role="status" data-testid="plan-status-notice">{statusNotice}</p>
  {/if}

  {#if exportNotice}
    <p class="nk-alert-success" role="status" data-testid="plan-export-status">{exportNotice}</p>
  {/if}

  {#if loadingPlan && !plan}
    <p class="nk-muted">{t("system.status.loading")}</p>
  {:else if !plan}
    <p class="nk-muted" data-testid="plan-empty-state">{t("ai.plan.empty_state")}</p>
  {:else}
    {#if hasConflict}
      <section
        class="nk-plan-conflict"
        role="alert"
        aria-label={t("ai.plan.conflict_title")}
        data-testid="plan-conflict-banner"
      >
        <h3 class="nk-plan-subtitle">{t("ai.plan.conflict_title")}</h3>
        <p class="nk-plan-conflict-desc">{t("ai.plan.conflict_desc")}</p>
        {#if conflictList.length > 0}
          <ul class="nk-plan-conflict-list">
            {#each conflictList as c, idx (`${idx}:${c.resource_uid}`)}
              <li>
                <span>{formatConflictSummary(c)}</span>
                {#if c.changed_fields && c.changed_fields.length > 0}
                  <span class="nk-plan-conflict-fields">
                    {t("ai.plan.conflict_fields", { fields: c.changed_fields.join(", ") })}
                  </span>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
        <div class="nk-row nk-plan-conflict-actions">
          <button
            type="button"
            class="nk-button"
            disabled={loadingPlan}
            data-testid="plan-reload-btn"
            onclick={() => void handleReload()}
          >
            {t("ai.plan.reload_btn")}
          </button>
          <button
            type="button"
            class="nk-button"
            data-testid="plan-keep-copy-btn"
            onclick={() => void handleKeepCopy()}
          >
            {t("ai.plan.keep_copy_btn")}
          </button>
          <button
            type="button"
            class="nk-button nk-button-primary"
            disabled={repreviewing}
            data-testid="plan-repreview-btn"
            onclick={() => void handleRepreview()}
          >
            {t("ai.plan.repreview_btn")}
          </button>
        </div>
        {#if keepCopyNotice}
          <p class="nk-plan-keep-copy-notice" role="status" data-testid="plan-keep-copy-notice">
            {t("ai.plan.keep_copy_notice")}
          </p>
        {/if}
      </section>
    {/if}

    {#if approval}
      <section class="nk-plan-box nk-plan-approval" data-testid="plan-approval-panel">
        <h3 class="nk-plan-subtitle">{t("ai.approval.panel_title")}</h3>
        <p class="nk-muted nk-plan-readonly-note" data-testid="plan-approval-nolock-note">
          {t("ai.approval.nolock_note")}
        </p>
        <dl class="nk-plan-dl">
          <div>
            <dt>{t("ai.approval.uid_label")}</dt>
            <dd class="nk-plan-mono" data-testid="plan-approval-uid">{approval.approval_uid}</dd>
          </div>
          <div>
            <dt>{t("ai.approval.status_label")}</dt>
            <dd>
              <span
                class={`nk-plan-status-pill nk-plan-approval-status-${approval.status}`}
                data-approval-status={approval.status}
                data-testid="plan-approval-status"
              >
                {approvalStatusLabel(t, approval.status)}
              </span>
            </dd>
          </div>
          <div>
            <dt>{t("ai.approval.hash_label")}</dt>
            <dd class="nk-plan-mono" data-testid="plan-approval-hash">{approval.bound_plan_hash}</dd>
          </div>
          <div>
            <dt>{t("ai.approval.expires_label")}</dt>
            <dd data-testid="plan-approval-expires">{formatExpiresAt(approval.expires_at_ms)}</dd>
          </div>
          {#if approval.decided_by_uid}
            <div>
              <dt>{t("ai.approval.decided_by")}</dt>
              <dd data-testid="plan-approval-decided-by">{approval.decided_by_uid}</dd>
            </div>
          {/if}
          {#if approval.decision_reason}
            <div>
              <dt>{t("ai.approval.decision_reason")}</dt>
              <dd data-testid="plan-approval-decision-reason">{approval.decision_reason}</dd>
            </div>
          {/if}
          {#if approval.lock_verified_at_ms}
            <div>
              <dt>{t("ai.approval.lock_verified")}</dt>
              <dd data-testid="plan-approval-lock-verified">
                {formatExpiresAt(approval.lock_verified_at_ms)}
              </dd>
            </div>
          {/if}
        </dl>

        {#if approval.status === "pending" && approval.block_reason}
          <p class="nk-plan-warning" role="alert" data-testid="plan-approval-block-reason">
            {formatApprovalError(t, { code: approval.block_reason, message: approval.block_reason })}
          </p>
        {/if}

        {#if approval.status === "pending" || canRevokeApproval(approval)}
          <div class="nk-field nk-plan-approval-reason">
            <label for="nk-plan-approval-reason">{t("ai.approval.reason_label")}</label>
            <input
              id="nk-plan-approval-reason"
              class="nk-input"
              type="text"
              placeholder={t("ai.approval.reason_placeholder")}
              data-testid="plan-approval-reason-input"
              bind:value={decisionReason}
            />
          </div>
          <div class="nk-row nk-plan-approval-actions">
            {#if approval.status === "pending"}
              <button
                type="button"
                class="nk-button nk-button-primary"
                disabled={decidingAction !== null || loadingPlan || repreviewing}
                data-testid="plan-approve-btn"
                onclick={() => void handleApprove()}
              >
                {decidingAction === "approve"
                  ? t("ai.approval.approving")
                  : t("ai.approval.approve_btn")}
              </button>
              <button
                type="button"
                class="nk-button nk-button-danger"
                disabled={decidingAction !== null || loadingPlan || repreviewing}
                data-testid="plan-reject-btn"
                onclick={() => void handleReject()}
              >
                {decidingAction === "reject"
                  ? t("ai.approval.rejecting")
                  : t("ai.approval.reject_btn")}
              </button>
            {/if}
            {#if approval.status === "approved" && !approval.consumed_at_ms}
              <button
                type="button"
                class="nk-button nk-button-primary"
                disabled={executingRun || decidingAction !== null || loadingPlan}
                data-testid="plan-execute-btn"
                onclick={() => void handleExecuteApprovedPlan()}
              >
                {executingRun ? t("ai.run.executing") : t("ai.run.execute_btn")}
              </button>
            {/if}
            {#if canRevokeApproval(approval)}
              <button
                type="button"
                class="nk-button"
                disabled={decidingAction !== null || loadingPlan || repreviewing || executingRun}
                data-testid="plan-revoke-btn"
                onclick={() => void handleRevoke()}
              >
                {decidingAction === "revoke"
                  ? t("ai.approval.revoking")
                  : t("ai.approval.revoke_btn")}
              </button>
            {/if}
          </div>
        {/if}

        {#if latestRun}
          <div class="nk-row" style="margin-top: 0.35rem;">
            <button
              type="button"
              class="nk-button"
              data-testid="plan-open-run-btn"
              onclick={handleOpenLatestRun}
            >
              {t("ai.run.open_latest_btn")} ({latestRun.run_uid})
            </button>
          </div>
        {/if}
      </section>
    {/if}

    {#if runDrawerOpen && RunStatusDrawerComp}
      <RunStatusDrawerComp
        {t}
        {locale}
        projectUid={effectiveProjectUid}
        initialRunUid={latestRun?.run_uid ?? null}
        initialRun={latestRun}
        onClose={() => (runDrawerOpen = false)}
        onRunUpdated={(updated: AiRunDetail) => {
          latestRun = updated;
        }}
      />
    {/if}

    <section class="nk-plan-box" data-testid="plan-meta">
      <h3 class="nk-plan-subtitle">{t("ai.plan.meta_title")}</h3>
      <dl class="nk-plan-dl">
        <div>
          <dt>{t("ai.plan.meta_plan_title")}</dt>
          <dd data-testid="plan-meta-title">{plan.title}</dd>
        </div>
        <div>
          <dt>{t("ai.plan.meta_status")}</dt>
          <dd data-testid="plan-meta-status">{planStatusLabel(plan.status)}</dd>
        </div>
        <div>
          <dt>{t("ai.plan.meta_initiator")}</dt>
          <dd data-testid="plan-meta-initiator">{plan.initiator_uid}</dd>
        </div>
        <div>
          <dt>{t("ai.plan.meta_executor")}</dt>
          <dd data-testid="plan-meta-executor">{plan.executor_uid}</dd>
        </div>
        <div>
          <dt>{t("ai.plan.meta_project")}</dt>
          <dd data-testid="plan-meta-project">{plan.project_uid}</dd>
        </div>
        <div>
          <dt>{t("ai.plan.meta_channel")}</dt>
          <dd data-testid="plan-meta-channel">{plan.channel}</dd>
        </div>
        <div>
          <dt>{t("ai.plan.meta_hash")}</dt>
          <dd class="nk-plan-mono" data-testid="plan-meta-hash">{plan.plan_hash}</dd>
        </div>
        <div>
          <dt>{t("ai.plan.meta_expires")}</dt>
          <dd data-testid="plan-meta-expires">{formatExpiresAt(plan.expires_at_ms)}</dd>
        </div>
        <div>
          <dt>{t("ai.plan.meta_scope")}</dt>
          <dd data-testid="plan-meta-scope">{formatStructuredValue(plan.scope)}</dd>
        </div>
        <div>
          <dt>{t("ai.plan.meta_input_versions")}</dt>
          <dd data-testid="plan-meta-input-versions">{formatStructuredValue(plan.input_versions)}</dd>
        </div>
        <div>
          <dt>{t("ai.plan.meta_target_versions")}</dt>
          <dd data-testid="plan-meta-target-versions">{formatStructuredValue(plan.target_versions)}</dd>
        </div>
      </dl>
    </section>

    <section class="nk-plan-box" data-testid="plan-impact">
      <h3 class="nk-plan-subtitle">{t("ai.plan.impact_title")}</h3>
      <dl class="nk-plan-impact-grid">
        <div class="nk-plan-metric">
          <dt>{t("ai.plan.impact_active")}</dt>
          <dd data-testid="plan-impact-active">{plan.impact_summary.active_items_count}</dd>
        </div>
        <div class="nk-plan-metric">
          <dt>{t("ai.plan.impact_canceled")}</dt>
          <dd data-testid="plan-impact-canceled">{plan.impact_summary.canceled_items_count}</dd>
        </div>
        <div class="nk-plan-metric">
          <dt>{t("ai.plan.impact_broken")}</dt>
          <dd data-testid="plan-impact-broken">{plan.impact_summary.broken_dependency_count}</dd>
        </div>
        <div class="nk-plan-metric">
          <dt>{t("ai.plan.impact_amount")}</dt>
          <dd data-testid="plan-impact-amount">{formatAmount(plan.impact_summary.total_amount)}</dd>
        </div>
        <div class="nk-plan-metric">
          <dt>{t("ai.plan.impact_tokens")}</dt>
          <dd data-testid="plan-impact-tokens">{plan.impact_summary.estimated_tokens}</dd>
        </div>
      </dl>
      <p
        class={plan.impact_summary.valid_for_approval ? "nk-plan-valid-badge" : "nk-plan-invalid-badge"}
        data-testid="plan-impact-validity"
      >
        {plan.impact_summary.valid_for_approval
          ? t("ai.plan.impact_valid")
          : t("ai.plan.impact_invalid")}
      </p>
      {#if policyPreview}
        <p class="nk-plan-policy-row" data-testid="plan-policy-badge" data-decision={policyPreview.decision}>
          <span class="nk-muted">{t("ai.policy.plan_badge_label")}:</span>
          <span class={`nk-plan-status-pill nk-plan-policy-${policyPreview.decision}`}>
            {policyDecisionLabel(t, policyPreview.decision)}
          </span>
          <span class="nk-muted">
            {formatPolicyReason(t, policyPreview.reason_code, policyPreview.reason)}
          </span>
        </p>
      {/if}
      {#if plan.impact_summary.broken_dependency_count > 0}
        <p class="nk-plan-warning" role="alert" data-testid="plan-invalid-warning">
          {t("ai.plan.broken_dep_warning", { count: plan.impact_summary.broken_dependency_count })}
        </p>
      {:else if !plan.impact_summary.valid_for_approval || plan.status === "invalid"}
        <p class="nk-plan-warning" role="alert" data-testid="plan-invalid-warning">
          {t("ai.plan.invalid_plan_warning")}
        </p>
      {/if}
    </section>

    <section class="nk-plan-section">
      <h3 class="nk-plan-subtitle">{t("ai.plan.filter_title")}</h3>
      <form class="nk-plan-filters" onsubmit={handleFilterSubmit}>
        <div class="nk-field">
          <label for="nk-plan-filter-status">{t("ai.plan.filter_status")}</label>
          <select
            id="nk-plan-filter-status"
            class="nk-input"
            data-testid="plan-filter-status"
            value={filterStatus}
            onchange={handleFilterStatusChange}
          >
            <option value="">{t("ai.plan.filter_all")}</option>
            <option value="active">{t("ai.plan.item_status.active")}</option>
            <option value="canceled">{t("ai.plan.item_status.canceled")}</option>
            <option value="dependency_broken">{t("ai.plan.item_status.dependency_broken")}</option>
          </select>
        </div>

        <div class="nk-field">
          <label for="nk-plan-filter-kind">{t("ai.plan.filter_kind")}</label>
          <select
            id="nk-plan-filter-kind"
            class="nk-input"
            data-testid="plan-filter-kind"
            value={filterKind}
            onchange={handleFilterKindChange}
          >
            <option value="">{t("ai.plan.filter_all")}</option>
            {#each kindFilterOptions as kind (kind)}
              <option value={kind}>{resourceKindLabel(kind)}</option>
            {/each}
          </select>
        </div>

        <div class="nk-field">
          <label for="nk-plan-filter-q">{t("ai.plan.filter_q")}</label>
          <input
            id="nk-plan-filter-q"
            class="nk-input"
            type="search"
            placeholder={t("ai.plan.filter_q_placeholder")}
            data-testid="plan-filter-q"
            value={filterQuery}
            oninput={handleFilterQueryInput}
          />
        </div>
      </form>

      {#if loadingItems && items.length === 0}
        <p class="nk-muted">{t("system.status.loading")}</p>
      {:else if items.length === 0}
        <p class="nk-muted" data-testid="plan-items-empty">{t("ai.plan.items_empty")}</p>
      {:else}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div
          class="nk-plan-table-wrap"
          role="region"
          aria-label={t("ai.plan.filter_title")}
          tabindex="0"
        >
          <table class="nk-plan-table" data-testid="plan-items-list">
            <thead>
              <tr>
                <th scope="col">{t("ai.plan.col_select")}</th>
                <th scope="col">{t("ai.plan.col_resource")}</th>
                <th scope="col">{t("ai.plan.col_diff")}</th>
                <th scope="col">{t("ai.plan.col_status")}</th>
              </tr>
            </thead>
            <tbody>
              {#each items as item (item.item_uid)}
                {@const diffs = normalizeDiffEntries(item)}
                <tr
                  class={`nk-plan-row nk-plan-row-${item.item_status}`}
                  data-testid={`plan-item-row-${item.item_uid}`}
                >
                  <td>
                    <label class="nk-sr-only" for={`nk-plan-toggle-${item.item_uid}`}>
                      {t("ai.plan.toggle_label", { uid: item.item_uid })}
                    </label>
                    <input
                      id={`nk-plan-toggle-${item.item_uid}`}
                      type="checkbox"
                      checked={item.selected}
                      disabled={togglingItemUid === item.item_uid || (plan.status !== "draft" && plan.status !== "invalid")}
                      data-testid={`plan-toggle-${item.item_uid}`}
                      onchange={() => void handleToggleItem(item)}
                    />
                  </td>
                  <td>
                    <div class="nk-plan-resource">
                      <strong>#{item.seq_no} {resourceKindLabel(item.resource_kind)}</strong>
                      <span class="nk-plan-mono">{item.resource_uid ?? t("ai.plan.none")}</span>
                      <span class="nk-muted">
                        {actionKindLabel(item.action_kind)} · {riskLevelLabel(item.risk_level)}
                      </span>
                      {#if item.depends_on && item.depends_on.length > 0}
                        <span class="nk-muted">
                          {t("ai.plan.depends_on", { deps: item.depends_on.join(", ") })}
                        </span>
                      {/if}
                    </div>
                  </td>
                  <td>
                    {#if diffs.length === 0}
                      <span class="nk-muted">{t("ai.plan.diff_none")}</span>
                    {:else}
                      <ul class="nk-plan-diff-list">
                        {#each diffs as d, dIdx (`${dIdx}:${d.field}`)}
                          <li>
                            <strong>{d.field}</strong>:
                            <span class="nk-plan-before">{t("ai.plan.diff_before")}: {d.before}</span>
                            <span class="nk-plan-after">{t("ai.plan.diff_after")}: {d.after}</span>
                          </li>
                        {/each}
                      </ul>
                    {/if}
                  </td>
                  <td>
                    <span
                      class={`nk-plan-status-pill nk-plan-status-${item.item_status}`}
                      data-item-status={item.item_status}
                      data-testid={`plan-item-status-${item.item_uid}`}
                    >
                      {itemStatusLabel(item.item_status)}
                    </span>
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}

      <div class="nk-row nk-plan-pagination">
        <button
          type="button"
          class="nk-button"
          disabled={currentPage <= 1 || loadingItems}
          data-testid="plan-page-prev"
          onclick={handlePrevPage}
        >
          {t("ai.plan.page_prev")}
        </button>
        <span class="nk-muted" data-testid="plan-page-info">
          {t("ai.plan.page_info", { page: currentPage, totalPages, total: itemsTotal })}
        </span>
        <button
          type="button"
          class="nk-button"
          disabled={!hasMore || loadingItems}
          data-testid="plan-page-next"
          onclick={handleNextPage}
        >
          {t("ai.plan.page_next")}
        </button>
      </div>
    </section>

    <div class="nk-row nk-plan-footer">
      <button
        type="button"
        class="nk-button"
        disabled={exporting}
        data-testid="plan-export-btn"
        onclick={() => void handleExportCsv()}
      >
        {exporting ? t("ai.plan.exporting") : t("ai.plan.export_btn")}
      </button>
      <button
        type="button"
        class="nk-button nk-button-primary"
        disabled={isSubmitDisabled}
        data-testid="plan-submit-btn"
        onclick={() => void handleSubmitForApproval()}
      >
        {submitting ? t("ai.plan.submitting") : t("ai.plan.submit_btn")}
      </button>
    </div>
  {/if}
</section>

<style>
  .nk-plan-drawer {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
    border-radius: 1.15rem;
    padding: 0.95rem;
  }

  .nk-plan-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    flex-wrap: wrap;
  }

  .nk-plan-brand {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    min-width: 0;
  }

  .nk-plan-medallion {
    width: 1.85rem;
    height: 1.85rem;
    border-radius: 0.6rem;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--nk-accent, #38bdf8);
    background: rgba(56, 189, 248, 0.16);
    flex-shrink: 0;
  }

  .nk-plan-title {
    margin: 0;
    font-size: 0.98rem;
    font-weight: 700;
  }

  .nk-plan-icon-pill {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    border-radius: 999px;
    padding: 0.28rem 0.62rem;
    font-size: 0.78rem;
  }

  .nk-plan-close-btn {
    width: 1.85rem;
    height: 1.85rem;
    border-radius: 999px;
    border: none;
    background: rgba(148, 163, 184, 0.14);
    color: var(--nk-text);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    flex-shrink: 0;
  }

  .nk-plan-close-btn:hover {
    background: rgba(148, 163, 184, 0.24);
  }

  .nk-plan-subtitle {
    margin: 0 0 0.45rem 0;
    font-size: 0.8rem;
    font-weight: 650;
    letter-spacing: 0.03em;
    text-transform: uppercase;
    color: var(--nk-text-muted);
  }

  .nk-plan-readonly-note {
    margin: 0;
    font-size: 0.82rem;
  }

  .nk-plan-loader {
    display: flex;
    align-items: flex-end;
    gap: 0.5rem;
    flex-wrap: wrap;
  }

  .nk-plan-loader-field {
    flex: 1 1 12rem;
    margin-bottom: 0;
  }

  /* Rule 3: subtle hairline section dividers inside glass drawer */
  .nk-plan-box {
    background: rgba(148, 163, 184, 0.06);
    border: none;
    border-top: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.14));
    border-radius: 0.75rem;
    padding: 0.68rem;
    font-size: 0.84rem;
  }

  .nk-plan-dl {
    margin: 0;
    display: grid;
    gap: 0.3rem;
  }

  .nk-plan-dl > div {
    display: flex;
    justify-content: space-between;
    gap: 0.5rem;
  }

  .nk-plan-dl dt {
    font-weight: 600;
    color: var(--nk-text-muted);
  }

  .nk-plan-dl dd {
    margin: 0;
    text-align: right;
    word-break: break-word;
    color: var(--nk-text);
  }

  .nk-plan-mono {
    font-family: var(--nk-font-mono, monospace);
    font-size: 0.8rem;
    word-break: break-all;
  }

  .nk-plan-impact-grid {
    margin: 0 0 0.55rem 0;
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(6.2rem, 1fr));
    gap: 0.45rem;
  }

  .nk-plan-metric {
    background: rgba(148, 163, 184, 0.09);
    border: none;
    border-radius: 0.65rem;
    padding: 0.45rem 0.55rem;
  }

  .nk-plan-metric dt {
    font-size: 0.74rem;
    color: var(--nk-text-muted);
    font-weight: 600;
  }

  .nk-plan-metric dd {
    margin: 0.15rem 0 0 0;
    font-size: 1rem;
    font-weight: 700;
    color: var(--nk-text);
    font-variant-numeric: tabular-nums;
  }

  /* Dual-theme-safe translucent semantic pills */
  .nk-plan-valid-badge {
    margin: 0;
    display: inline-block;
    padding: 0.2rem 0.58rem;
    border-radius: 999px;
    background: rgba(34, 197, 94, 0.16);
    color: #4ade80;
    border: 1px solid rgba(34, 197, 94, 0.32);
    font-weight: 600;
    font-size: 0.8rem;
  }

  :global(html[data-theme="light"]) .nk-plan-valid-badge {
    color: #166534;
    background: rgba(34, 197, 94, 0.12);
  }

  .nk-plan-invalid-badge {
    margin: 0;
    display: inline-block;
    padding: 0.2rem 0.58rem;
    border-radius: 999px;
    background: rgba(239, 68, 68, 0.16);
    color: #fca5a5;
    border: 1px solid rgba(239, 68, 68, 0.34);
    font-weight: 600;
    font-size: 0.8rem;
  }

  :global(html[data-theme="light"]) .nk-plan-invalid-badge {
    color: #991b1b;
    background: rgba(239, 68, 68, 0.12);
  }

  .nk-plan-warning {
    margin: 0.5rem 0 0 0;
    padding: 0.55rem 0.68rem;
    border-radius: 0.7rem;
    background: rgba(245, 158, 11, 0.14);
    color: #fcd34d;
    border: 1px solid rgba(245, 158, 11, 0.35);
    font-size: 0.84rem;
    font-weight: 500;
  }

  :global(html[data-theme="light"]) .nk-plan-warning {
    color: #92400e;
    background: rgba(245, 158, 11, 0.12);
  }

  .nk-plan-conflict {
    padding: 0.75rem;
    border-radius: 0.85rem;
    background: rgba(239, 68, 68, 0.13);
    color: #fecaca;
    border: 1px solid rgba(239, 68, 68, 0.35);
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }

  :global(html[data-theme="light"]) .nk-plan-conflict {
    color: #991b1b;
    background: rgba(239, 68, 68, 0.09);
  }

  .nk-plan-conflict-desc {
    margin: 0;
    font-size: 0.84rem;
  }

  .nk-plan-conflict-list {
    margin: 0;
    padding-left: 1.1rem;
    font-size: 0.82rem;
    display: grid;
    gap: 0.25rem;
  }

  .nk-plan-conflict-fields {
    display: block;
    font-size: 0.78rem;
    opacity: 0.88;
  }

  .nk-plan-conflict-actions {
    gap: 0.45rem;
  }

  .nk-plan-keep-copy-notice {
    margin: 0;
    padding: 0.45rem 0.6rem;
    border-radius: 0.65rem;
    background: rgba(148, 163, 184, 0.14);
    color: var(--nk-text);
    border: none;
    font-size: 0.82rem;
  }

  .nk-plan-section {
    border-top: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.16));
    padding-top: 0.7rem;
    display: flex;
    flex-direction: column;
    gap: 0.6rem;
  }

  .nk-plan-filters {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(8.5rem, 1fr));
    gap: 0.5rem;
  }

  .nk-plan-filters .nk-field {
    margin-bottom: 0;
  }

  .nk-plan-table-wrap {
    overflow-x: auto;
    border: none;
    border-radius: 0.65rem;
  }

  .nk-plan-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.82rem;
  }

  .nk-plan-table th,
  .nk-plan-table td {
    text-align: left;
    vertical-align: top;
    padding: 0.5rem 0.52rem;
    border-bottom: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.14));
  }

  .nk-plan-table thead th {
    background: transparent;
    color: var(--nk-text-muted);
    font-weight: 600;
    font-size: 0.76rem;
  }

  .nk-plan-row-canceled {
    background: rgba(148, 163, 184, 0.08);
  }

  .nk-plan-row-dependency_broken {
    background: rgba(245, 158, 11, 0.1);
  }

  .nk-plan-resource {
    display: flex;
    flex-direction: column;
    gap: 0.15rem;
  }

  .nk-plan-diff-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 0.25rem;
  }

  .nk-plan-before {
    display: block;
    color: var(--nk-text-muted);
  }

  .nk-plan-after {
    display: block;
    color: var(--nk-text);
    font-weight: 600;
  }

  .nk-plan-status-pill {
    display: inline-block;
    padding: 0.15rem 0.5rem;
    border-radius: 999px;
    font-size: 0.76rem;
    font-weight: 600;
    white-space: nowrap;
  }

  .nk-plan-status-active,
  .nk-plan-approval-status-approved,
  .nk-plan-approval-status-consumed,
  .nk-plan-policy-auto_commit_pre_authorized {
    background: rgba(34, 197, 94, 0.16);
    color: #4ade80;
    border: 1px solid rgba(34, 197, 94, 0.32);
  }

  :global(html[data-theme="light"]) .nk-plan-status-active,
  :global(html[data-theme="light"]) .nk-plan-approval-status-approved,
  :global(html[data-theme="light"]) .nk-plan-approval-status-consumed,
  :global(html[data-theme="light"]) .nk-plan-policy-auto_commit_pre_authorized {
    color: #166534;
    background: rgba(34, 197, 94, 0.12);
  }

  .nk-plan-status-canceled {
    background: rgba(148, 163, 184, 0.14);
    color: var(--nk-text-muted);
    border: 1px solid rgba(148, 163, 184, 0.24);
  }

  .nk-plan-status-dependency_broken,
  .nk-plan-approval-status-expired,
  .nk-plan-approval-status-superseded,
  .nk-plan-policy-per_action_manual_confirm {
    background: rgba(245, 158, 11, 0.16);
    color: #fcd34d;
    border: 1px solid rgba(245, 158, 11, 0.34);
  }

  :global(html[data-theme="light"]) .nk-plan-status-dependency_broken,
  :global(html[data-theme="light"]) .nk-plan-approval-status-expired,
  :global(html[data-theme="light"]) .nk-plan-approval-status-superseded,
  :global(html[data-theme="light"]) .nk-plan-policy-per_action_manual_confirm {
    color: #92400e;
    background: rgba(245, 158, 11, 0.12);
  }

  .nk-plan-pagination {
    justify-content: space-between;
  }

  .nk-plan-footer {
    border-top: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.16));
    padding-top: 0.65rem;
    justify-content: flex-end;
  }

  .nk-plan-approval {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }

  .nk-plan-approval-reason {
    margin-top: 0.25rem;
    margin-bottom: 0;
  }

  .nk-plan-approval-actions {
    gap: 0.45rem;
  }

  .nk-plan-approval-status-pending,
  .nk-plan-policy-default_preview {
    background: rgba(56, 189, 248, 0.16);
    color: #7dd3fc;
    border: 1px solid rgba(56, 189, 248, 0.32);
  }

  :global(html[data-theme="light"]) .nk-plan-approval-status-pending,
  :global(html[data-theme="light"]) .nk-plan-policy-default_preview {
    color: #0369a1;
    background: rgba(14, 165, 233, 0.12);
  }

  .nk-plan-approval-status-rejected,
  .nk-plan-approval-status-revoked,
  .nk-plan-policy-forbidden {
    background: rgba(239, 68, 68, 0.16);
    color: #fca5a5;
    border: 1px solid rgba(239, 68, 68, 0.34);
  }

  :global(html[data-theme="light"]) .nk-plan-approval-status-rejected,
  :global(html[data-theme="light"]) .nk-plan-approval-status-revoked,
  :global(html[data-theme="light"]) .nk-plan-policy-forbidden {
    color: #991b1b;
    background: rgba(239, 68, 68, 0.12);
  }

  .nk-plan-policy-row {
    margin: 0.45rem 0 0 0;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
    font-size: 0.8rem;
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

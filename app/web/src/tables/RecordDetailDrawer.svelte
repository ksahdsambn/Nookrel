<!--
  T068: Record Detail Drawer — visible fields (inline edit), attachments,
  comments, version history, copyable deep link, and bidirectional Task <-> Record linkage.
  Zero hardcoded UI strings: every label resolves through `ft(...)`.
-->
<script lang="ts">
  import { apiRequest, type ApiError } from "../api/client";
  import type { Locale } from "../i18n/index";
  import { liquidGlass } from "../ui/liquidGlass";
  import { formatTableApiError } from "./tableErrorFormat";
  import {
    formatComputedTimestamp,
    formatDerivedCellValue,
    formatDerivedErrorLabel,
    formatDerivedValue,
    getComputedError,
    getComputedStatus,
    getDerivedError,
    hasLastValidValue,
    isRedactedCell,
  } from "./derivedFormat";
  import type {
    FieldDef,
    RecordDetailPayload,
    RecordItem,
    RelationLinkItemDto,
    Translator,
  } from "./types";

  const READONLY_SYSTEM_TYPES = new Set([
    "auto_number",
    "created_at",
    "created_by",
    "updated_at",
    "updated_by",
    "formula",
    "lookup",
    "rollup",
    "relation",
  ]);

  interface SelectOption {
    id: string;
    label: string;
  }

  interface RelationCandidateOption {
    record_uid: string;
    label: string;
  }

  let {
    ft,
    locale = "zh-CN",
    projectUid,
    tableUid,
    recordUid,
    tableSchemaVersion = 1,
    canWrite = false,
    leaseToken = null,
    returnLabel = null,
    onReturn = null,
    onClose,
    onRecordUpdated,
    onRecordDeleted,
    onRelationsUpdated,
    onOpenTask,
  }: {
    ft: Translator;
    locale?: Locale;
    projectUid: string;
    tableUid: string;
    recordUid: string | null;
    tableSchemaVersion?: number;
    canWrite?: boolean;
    leaseToken?: string | null;
    returnLabel?: string | null;
    onReturn?: (() => void) | null;
    onClose: () => void;
    onRecordUpdated?: (record: RecordItem) => void;
    onRecordDeleted?: (recordUid: string) => void;
    onRelationsUpdated?: () => void;
    onOpenTask?: (taskUid: string) => void;
  } = $props();

  let detail = $state<RecordDetailPayload | null>(null);
  let loading = $state(false);
  let saving = $state(false);
  let confirmingDelete = $state(false);
  let accessDenied = $state(false);
  let errorMsg = $state<string | null>(null);
  let noticeMsg = $state<string | null>(null);
  let activeTab = $state<"fields" | "comments" | "history" | "links">("fields");

  let fieldDrafts = $state<Record<string, string>>({});
  let initialFieldDrafts = $state<Record<string, string>>({});
  let commentDraft = $state("");
  let attachFileUid = $state("");
  let linkTaskUid = $state("");
  let loadSeq = 0;

  // T075 Cross-table relation links & candidates state
  let relationLinksByField = $state<Record<string, RelationLinkItemDto[]>>({});
  let relationLoadingByField = $state<Record<string, boolean>>({});
  let relationCandidatesByTable = $state<Record<string, RelationCandidateOption[]>>({});
  let relationPickerDraft = $state<Record<string, string>>({});

  const deepLinkPath = $derived.by(() => {
    if (!detail) return "";
    if (detail.deep_link && detail.deep_link.trim() !== "") {
      return detail.deep_link;
    }
    return `/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/records/${encodeURIComponent(detail.record.record_uid)}`;
  });

  const fieldNameByUid = $derived.by(() => {
    const map = new Map<string, string>();
    if (detail) {
      for (const f of detail.visible_fields) {
        map.set(f.field_uid, f.name);
      }
    }
    return map;
  });

  const primaryRowDisplayTitle = $derived.by(() => {
    if (!detail) return "";
    const primaryField =
      detail.visible_fields.find((f) => f.is_primary) ?? detail.visible_fields[0] ?? null;
    if (!primaryField) return "";
    const raw = detail.record.values[primaryField.field_uid];
    if (raw === null || raw === undefined || isRedactedValue(raw) || getDerivedError(raw)) {
      return "";
    }
    if (typeof raw === "string") return raw.trim();
    if (typeof raw === "number" && Number.isFinite(raw)) return String(raw);
    return "";
  });

  function isReadonlyField(field: FieldDef): boolean {
    return READONLY_SYSTEM_TYPES.has(field.field_type);
  }

  function isRedactedValue(val: unknown): boolean {
    return isRedactedCell(val);
  }

  function getSelectOptions(field: FieldDef): SelectOption[] {
    const raw = field.config?.options;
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

  function formatErr(err: unknown): string {
    return formatTableApiError(err, ft, detail?.visible_fields ?? []);
  }

  function formatHistoryAction(action: string): string {
    const key = `tables.history.action.${action}`;
    const label = ft(key);
    return label === key ? action : label;
  }

  function formatChangedFields(fieldUids: string[]): string {
    return fieldUids.map((uid) => fieldNameByUid.get(uid) ?? uid).join(", ");
  }

  function hydrateDrafts(payload: RecordDetailPayload): void {
    const next: Record<string, string> = {};
    for (const f of payload.visible_fields) {
      const val = payload.record.values[f.field_uid];
      if (val === undefined || val === null || isRedactedValue(val) || getDerivedError(val)) {
        next[f.field_uid] = "";
      } else if (
        f.field_type === "lookup" ||
        f.field_type === "rollup" ||
        f.field_type === "formula"
      ) {
        next[f.field_uid] = formatDerivedValue(val, ft);
      } else if (typeof val === "object") {
        next[f.field_uid] = JSON.stringify(val);
      } else {
        next[f.field_uid] = String(val);
      }
    }
    fieldDrafts = next;
    initialFieldDrafts = { ...next };
  }

  function unwrapDetailResponse(
    raw: RecordDetailPayload | { detail: RecordDetailPayload },
  ): RecordDetailPayload {
    if (raw && typeof raw === "object" && "detail" in raw && raw.detail) {
      return raw.detail;
    }
    return raw as RecordDetailPayload;
  }

  function getRelationTargetTableUid(field: FieldDef): string {
    const raw = field.config?.target_table_uid;
    return typeof raw === "string" ? raw.trim() : "";
  }

  function isSingleTargetRelation(field: FieldDef): boolean {
    const raw = field.config?.cardinality;
    return raw === "one_to_one" || raw === "many_to_one";
  }

  function extractCandidateLabel(rec: RecordItem, primaryFieldUid: string | null): string {
    if (primaryFieldUid) {
      const pv = rec.values[primaryFieldUid];
      if (typeof pv === "string" && pv.trim() !== "") return pv.trim();
      if (typeof pv === "number" && Number.isFinite(pv)) return String(pv);
    }
    for (const val of Object.values(rec.values)) {
      if (typeof val === "string" && val.trim() !== "") return val.trim();
      if (typeof val === "number" && Number.isFinite(val)) return String(val);
    }
    return rec.record_uid;
  }

  async function loadRelationsForDetail(
    seq: number,
    puid: string,
    tuid: string,
    ruid: string,
    visibleFields: FieldDef[],
  ): Promise<void> {
    const relFields = visibleFields.filter((f) => f.field_type === "relation");
    if (relFields.length === 0) {
      if (seq === loadSeq) {
        relationLinksByField = {};
        relationLoadingByField = {};
        relationCandidatesByTable = {};
        relationPickerDraft = {};
      }
      return;
    }

    const loadingMap: Record<string, boolean> = {};
    for (const f of relFields) {
      loadingMap[f.field_uid] = true;
    }
    relationLoadingByField = loadingMap;

    const targetTableUids = Array.from(
      new Set(relFields.map((f) => getRelationTargetTableUid(f)).filter((uid) => uid.length > 0)),
    );

    const nextLinks: Record<string, RelationLinkItemDto[]> = {};
    const nextCandidates: Record<string, RelationCandidateOption[]> = {};

    await Promise.all([
      ...relFields.map(async (f) => {
        try {
          const res = await apiRequest<{ links: RelationLinkItemDto[] }>(
            `/api/v1/projects/${encodeURIComponent(puid)}/tables/${encodeURIComponent(tuid)}/records/${encodeURIComponent(ruid)}/relations/${encodeURIComponent(f.field_uid)}`,
          );
          nextLinks[f.field_uid] = Array.isArray(res.links) ? res.links : [];
        } catch {
          nextLinks[f.field_uid] = [];
        }
      }),
      ...targetTableUids.map(async (targetTblUid) => {
        try {
          const [recPage, tblMeta] = await Promise.all([
            apiRequest<{ records: RecordItem[] }>(
              `/api/v1/projects/${encodeURIComponent(puid)}/tables/${encodeURIComponent(targetTblUid)}/records?limit=50`,
            ),
            apiRequest<{ table?: { primary_field_uid?: string } }>(
              `/api/v1/projects/${encodeURIComponent(puid)}/tables/${encodeURIComponent(targetTblUid)}`,
            ).catch(() => null),
          ]);
          const primaryUid = tblMeta?.table?.primary_field_uid ?? null;
          const recs = Array.isArray(recPage.records) ? recPage.records : [];
          nextCandidates[targetTblUid] = recs.map((r) => ({
            record_uid: r.record_uid,
            label: extractCandidateLabel(r, primaryUid),
          }));
        } catch {
          nextCandidates[targetTblUid] = [];
        }
      }),
    ]);

    if (seq !== loadSeq) return;
    const doneLoading: Record<string, boolean> = {};
    for (const f of relFields) {
      doneLoading[f.field_uid] = false;
    }
    relationLinksByField = nextLinks;
    relationCandidatesByTable = nextCandidates;
    relationLoadingByField = doneLoading;
  }

  async function loadDetail(puid: string, tuid: string, ruid: string): Promise<void> {
    const seq = ++loadSeq;
    loading = true;
    accessDenied = false;
    errorMsg = null;
    try {
      const res = await apiRequest<RecordDetailPayload | { detail: RecordDetailPayload }>(
        `/api/v1/projects/${encodeURIComponent(puid)}/tables/${encodeURIComponent(tuid)}/records/${encodeURIComponent(ruid)}`,
      );
      if (seq !== loadSeq) return;
      const payload = unwrapDetailResponse(res);
      detail = payload;
      hydrateDrafts(payload);
      const resolvedTableUid = payload.table_uid || tuid;
      await loadRelationsForDetail(
        seq,
        puid,
        resolvedTableUid,
        payload.record.record_uid,
        payload.visible_fields,
      );
    } catch (err) {
      if (seq !== loadSeq) return;
      detail = null;
      fieldDrafts = {};
      initialFieldDrafts = {};
      relationLinksByField = {};
      relationLoadingByField = {};
      relationCandidatesByTable = {};
      relationPickerDraft = {};
      const status = err && typeof err === "object" && "status" in err ? (err as ApiError).status : 0;
      if (status === 404 || status === 403) {
        accessDenied = true;
        errorMsg = null;
      } else {
        errorMsg = formatErr(err);
      }
    } finally {
      if (seq === loadSeq) {
        loading = false;
      }
    }
  }

  $effect(() => {
    const ruid = recordUid;
    const puid = projectUid;
    const tuid = tableUid;
    confirmingDelete = false;
    if (ruid && puid && tuid) {
      noticeMsg = null;
      void loadDetail(puid, tuid, ruid);
    } else {
      detail = null;
      accessDenied = false;
      errorMsg = null;
      noticeMsg = null;
    }
  });

  function setTab(tab: "fields" | "comments" | "history" | "links"): void {
    activeTab = tab;
  }

  function handleFieldTextInput(fieldUid: string, event: Event): void {
    const target = event.currentTarget as HTMLInputElement | HTMLSelectElement;
    fieldDrafts = { ...fieldDrafts, [fieldUid]: target.value };
  }

  function handleFieldCheckboxChange(fieldUid: string, event: Event): void {
    const target = event.currentTarget as HTMLInputElement;
    fieldDrafts = { ...fieldDrafts, [fieldUid]: target.checked ? "true" : "false" };
  }

  function handleRelationPickerChange(fieldUid: string, event: Event): void {
    const target = event.currentTarget as HTMLSelectElement;
    relationPickerDraft = { ...relationPickerDraft, [fieldUid]: target.value };
  }

  async function handleLinkRelation(field: FieldDef): Promise<void> {
    if (!detail || !canWrite) return;
    const selectedUid = (relationPickerDraft[field.field_uid] ?? "").trim();
    if (!selectedUid) return;
    saving = true;
    errorMsg = null;
    noticeMsg = null;
    try {
      const currentLinks = relationLinksByField[field.field_uid] ?? [];
      let nextTargetUids: string[];
      if (isSingleTargetRelation(field)) {
        nextTargetUids = [selectedUid];
      } else {
        const existing = currentLinks
          .filter((l) => !l.stale)
          .map((l) => l.target_record_uid);
        nextTargetUids = existing.includes(selectedUid)
          ? existing
          : [...existing, selectedUid];
      }
      const resolvedTableUid = detail.table_uid || tableUid;
      const res = await apiRequest<{ links: RelationLinkItemDto[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(resolvedTableUid)}/records/${encodeURIComponent(detail.record.record_uid)}/relations/${encodeURIComponent(field.field_uid)}`,
        {
          method: "PUT",
          csrf: true,
          body: { target_record_uids: nextTargetUids },
        },
      );
      relationLinksByField = {
        ...relationLinksByField,
        [field.field_uid]: Array.isArray(res.links) ? res.links : [],
      };
      relationPickerDraft = { ...relationPickerDraft, [field.field_uid]: "" };
      noticeMsg = ft("tables.detail.saved");
      await loadDetail(projectUid, resolvedTableUid, detail.record.record_uid);
      if (detail) {
        onRecordUpdated?.(detail.record);
      }
      onRelationsUpdated?.();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      saving = false;
    }
  }

  async function handleUnlinkRelation(field: FieldDef, targetRecordUid: string): Promise<void> {
    if (!detail || !canWrite) return;
    saving = true;
    errorMsg = null;
    noticeMsg = null;
    try {
      const resolvedTableUid = detail.table_uid || tableUid;
      const res = await apiRequest<{ links: RelationLinkItemDto[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(resolvedTableUid)}/records/${encodeURIComponent(detail.record.record_uid)}/relations/${encodeURIComponent(field.field_uid)}`,
        {
          method: "DELETE",
          csrf: true,
          body: { target_record_uids: [targetRecordUid] },
        },
      );
      relationLinksByField = {
        ...relationLinksByField,
        [field.field_uid]: Array.isArray(res.links) ? res.links : [],
      };
      noticeMsg = ft("tables.detail.saved");
      await loadDetail(projectUid, resolvedTableUid, detail.record.record_uid);
      if (detail) {
        onRecordUpdated?.(detail.record);
      }
      onRelationsUpdated?.();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      saving = false;
    }
  }

  function handleSaveSubmit(event: SubmitEvent): void {
    event.preventDefault();
    void saveFields();
  }

  async function copyDeepLink(): Promise<void> {
    if (!detail) return;
    const fullUrl = `${window.location.origin}${deepLinkPath}`;
    try {
      await navigator.clipboard.writeText(fullUrl);
      noticeMsg = ft("tables.detail.link_copied");
    } catch {
      noticeMsg = deepLinkPath;
    }
  }

  async function saveFields(): Promise<void> {
    if (!detail || !canWrite) return;
    saving = true;
    errorMsg = null;
    noticeMsg = null;
    try {
      const valuesPatch: Record<string, unknown> = {};
      for (const f of detail.visible_fields) {
        if (isReadonlyField(f)) continue;
        const origVal = detail.record.values[f.field_uid];
        if (isRedactedValue(origVal)) continue;

        const raw = fieldDrafts[f.field_uid] ?? "";
        const initialRaw = initialFieldDrafts[f.field_uid] ?? "";
        if (raw === initialRaw) continue;

        if (raw.trim() === "") {
          valuesPatch[f.field_uid] = null;
        } else if (f.field_type === "checkbox") {
          valuesPatch[f.field_uid] = raw === "true";
        } else if (f.field_type === "integer") {
          const parsed = Number.parseInt(raw, 10);
          valuesPatch[f.field_uid] = Number.isNaN(parsed) ? raw : parsed;
        } else if (f.field_type === "decimal" || f.field_type === "percent") {
          const parsed = Number.parseFloat(raw);
          valuesPatch[f.field_uid] = Number.isNaN(parsed) ? raw : parsed;
        } else if (f.field_type === "currency" || f.field_type === "multi_select") {
          try {
            valuesPatch[f.field_uid] = JSON.parse(raw);
          } catch {
            valuesPatch[f.field_uid] = raw;
          }
        } else {
          valuesPatch[f.field_uid] = raw;
        }
      }

      if (Object.keys(valuesPatch).length === 0) {
        noticeMsg = ft("tables.detail.saved");
        return;
      }

      const targetTableUid = detail.table_uid || tableUid;
      const patchBody: Record<string, unknown> = {
        values: valuesPatch,
        expected_version: detail.record.version,
        expected_schema_version: detail.schema_version ?? tableSchemaVersion,
      };
      if (leaseToken) {
        patchBody.lease_token = leaseToken;
      }
      const res = await apiRequest<{ record: RecordItem }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(targetTableUid)}/records/${encodeURIComponent(detail.record.record_uid)}`,
        {
          method: "PATCH",
          csrf: true,
          body: patchBody,
        },
      );
      noticeMsg = ft("tables.detail.saved");
      onRecordUpdated?.(res.record);
      await loadDetail(projectUid, targetTableUid, detail.record.record_uid);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      saving = false;
    }
  }

  async function postComment(): Promise<void> {
    if (!detail || !canWrite || !commentDraft.trim()) return;
    saving = true;
    errorMsg = null;
    try {
      const targetTableUid = detail.table_uid || tableUid;
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(targetTableUid)}/records/${encodeURIComponent(detail.record.record_uid)}/comments`,
        {
          method: "POST",
          csrf: true,
          body: { body: commentDraft.trim() },
        },
      );
      commentDraft = "";
      await loadDetail(projectUid, targetTableUid, detail.record.record_uid);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      saving = false;
    }
  }

  async function attachFile(): Promise<void> {
    if (!detail || !canWrite || !attachFileUid.trim()) return;
    saving = true;
    errorMsg = null;
    try {
      const targetTableUid = detail.table_uid || tableUid;
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(targetTableUid)}/records/${encodeURIComponent(detail.record.record_uid)}/attachments`,
        {
          method: "POST",
          csrf: true,
          body: { file_uid: attachFileUid.trim() },
        },
      );
      attachFileUid = "";
      await loadDetail(projectUid, targetTableUid, detail.record.record_uid);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      saving = false;
    }
  }

  async function linkTask(): Promise<void> {
    if (!detail || !canWrite || !linkTaskUid.trim()) return;
    saving = true;
    errorMsg = null;
    try {
      const targetTableUid = detail.table_uid || tableUid;
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(targetTableUid)}/records/${encodeURIComponent(detail.record.record_uid)}/task-links`,
        {
          method: "POST",
          csrf: true,
          body: { task_uid: linkTaskUid.trim() },
        },
      );
      linkTaskUid = "";
      await loadDetail(projectUid, targetTableUid, detail.record.record_uid);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      saving = false;
    }
  }

  async function unlinkTask(taskUid: string): Promise<void> {
    if (!detail || !canWrite) return;
    saving = true;
    errorMsg = null;
    try {
      const targetTableUid = detail.table_uid || tableUid;
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(targetTableUid)}/records/${encodeURIComponent(detail.record.record_uid)}/task-links/${encodeURIComponent(taskUid)}`,
        {
          method: "DELETE",
          csrf: true,
        },
      );
      await loadDetail(projectUid, targetTableUid, detail.record.record_uid);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      saving = false;
    }
  }

  function handleOpenLinkedTask(taskUid: string): void {
    onOpenTask?.(taskUid);
  }

  function handleReturnClick(): void {
    onReturn?.();
  }

  function handleCloseClick(): void {
    confirmingDelete = false;
    onClose();
  }

  async function deleteCurrentRecord(): Promise<void> {
    if (!detail || !canWrite) return;
    saving = true;
    errorMsg = null;
    noticeMsg = null;
    try {
      const targetTableUid = detail.table_uid || tableUid;
      const deletedUid = detail.record.record_uid;
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(targetTableUid)}/records/${encodeURIComponent(deletedUid)}`,
        {
          method: "DELETE",
          csrf: true,
          body: {
            expected_version: detail.record.version,
            expected_schema_version: detail.schema_version ?? tableSchemaVersion,
            ...(leaseToken ? { lease_token: leaseToken } : {}),
          },
        },
      );
      confirmingDelete = false;
      onRecordDeleted?.(deletedUid);
      onClose();
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      saving = false;
    }
  }
</script>

{#if recordUid}
  <div
    class="nk-record-drawer liquid-glass liquid-glass--modal"
    use:liquidGlass
    role="dialog"
    aria-modal="true"
    aria-label={ft("tables.detail.drawer_label")}
    data-testid="record-detail-drawer"
  >
    <header class="nk-drawer-header">
      <div>
        <h2 class="nk-drawer-title" data-testid="record-detail-title">
          {primaryRowDisplayTitle || ft("tables.detail.title")}
        </h2>
        {#if detail}
          <div class="nk-drawer-meta">
            <span class="nk-muted" data-testid="record-detail-uid">{detail.record.record_uid}</span>
            <span class="nk-badge" data-testid="record-detail-version">
              {ft("tables.detail.version_label", { version: detail.record.version })}
            </span>
          </div>
        {/if}
      </div>
      <div class="nk-drawer-actions">
        {#if onReturn && returnLabel}
          <button
            type="button"
            class="nk-button"
            onclick={handleReturnClick}
            data-testid="record-drawer-return-btn"
          >
            {returnLabel}
          </button>
        {/if}
        {#if detail}
          <button
            type="button"
            class="nk-button"
            onclick={copyDeepLink}
            data-testid="record-copy-link"
          >
            {ft("tables.detail.copy_link")}
          </button>
        {/if}
        {#if canWrite && detail}
          {#if !confirmingDelete}
            <button
              type="button"
              class="nk-button nk-button-danger"
              disabled={saving}
              data-testid="record-detail-delete-btn"
              onclick={() => (confirmingDelete = true)}
            >
              {ft("tables.detail.delete_btn")}
            </button>
          {:else}
            <button
              type="button"
              class="nk-button nk-button-danger"
              disabled={saving}
              data-testid="record-detail-delete-confirm-btn"
              onclick={() => void deleteCurrentRecord()}
            >
              {ft("tables.detail.delete_confirm_btn")}
            </button>
            <button
              type="button"
              class="nk-button"
              disabled={saving}
              data-testid="record-detail-delete-cancel-btn"
              onclick={() => (confirmingDelete = false)}
            >
              {ft("tables.detail.delete_cancel_btn")}
            </button>
          {/if}
        {/if}
        <button
          type="button"
          class="nk-button"
          onclick={handleCloseClick}
          aria-label={ft("tables.detail.close")}
          data-testid="record-detail-close"
        >
          {ft("tables.detail.close")}
        </button>
      </div>
    </header>

    {#if accessDenied}
      <div class="nk-alert-error" role="alert" data-testid="record-deep-link-denied">
        <strong>{ft("tables.detail.denied_title")}</strong>
        <p class="nk-denied-detail">{ft("tables.detail.denied_detail")}</p>
      </div>
    {:else}
      {#if errorMsg}
        <div class="nk-alert-error" role="alert" data-testid="record-detail-error">{errorMsg}</div>
      {/if}
      {#if noticeMsg}
        <div class="nk-alert-success" role="status" data-testid="record-detail-notice">{noticeMsg}</div>
      {/if}

      {#if loading}
        <p class="nk-muted">{ft("tables.detail.loading")}</p>
      {:else if detail}
        <div class="nk-deeplink-bar">
          <span class="nk-muted">{ft("tables.detail.deep_link_label")}</span>
          <code class="nk-deeplink-code" data-testid="record-deep-link-path">{deepLinkPath}</code>
        </div>

        <nav class="nk-drawer-tabs" aria-label={ft("tables.detail.sections_label")}>
          <button
            type="button"
            class:active={activeTab === "fields"}
            aria-pressed={activeTab === "fields"}
            data-testid="record-tab-fields"
            onclick={() => setTab("fields")}
          >
            {ft("tables.detail.tab_fields")}
          </button>
          <button
            type="button"
            class:active={activeTab === "links"}
            aria-pressed={activeTab === "links"}
            data-testid="record-tab-links"
            onclick={() => setTab("links")}
          >
            {ft("tables.detail.tab_links", { count: detail.linked_tasks.length })}
          </button>
          <button
            type="button"
            class:active={activeTab === "comments"}
            aria-pressed={activeTab === "comments"}
            data-testid="record-tab-comments"
            onclick={() => setTab("comments")}
          >
            {ft("tables.detail.tab_comments", { count: detail.comments.length })}
          </button>
          <button
            type="button"
            class:active={activeTab === "history"}
            aria-pressed={activeTab === "history"}
            data-testid="record-tab-history"
            onclick={() => setTab("history")}
          >
            {ft("tables.detail.tab_history", { count: detail.history.length })}
          </button>
        </nav>

        <div class="nk-drawer-body">
          {#if activeTab === "fields"}
            {#if (detail.hidden_sensitive_count ?? 0) > 0}
              <p class="nk-muted" data-testid="record-hidden-sensitive-notice">
                {ft("tables.detail.sensitive_hidden_notice", { count: detail.hidden_sensitive_count ?? 0 })}
              </p>
            {/if}

            <form onsubmit={handleSaveSubmit} data-testid="record-detail-fields-form">
              {#each detail.visible_fields as field (field.field_uid)}
                {#if field.field_type === "relation"}
                  {@const relLinks = relationLinksByField[field.field_uid] ?? []}
                  {@const relLoading = relationLoadingByField[field.field_uid] === true}
                  {@const targetTblUid = getRelationTargetTableUid(field)}
                  {@const candidates = relationCandidatesByTable[targetTblUid] ?? []}
                  <div
                    class="nk-field nk-relation-field"
                    data-testid={`record-relation-field-${field.field_uid}`}
                  >
                    {#if canWrite}
                      <label for={`rec-f-${field.field_uid}`}>{field.name}</label>
                    {:else}
                      <span class="nk-relation-field-label">{field.name}</span>
                    {/if}

                    {#if relLoading}
                      <p class="nk-muted nk-relation-empty">{ft("tables.relation.loading")}</p>
                    {:else if relLinks.length === 0}
                      <p class="nk-muted nk-relation-empty">{ft("tables.relation.empty")}</p>
                    {:else}
                      <ul class="nk-relation-chips">
                        {#each relLinks as link, linkIdx (`${link.target_record_uid}:${link.position}:${linkIdx}`)}
                          <li
                            class="nk-relation-chip"
                            data-testid={`record-relation-link-${field.field_uid}-${link.target_record_uid}`}
                          >
                            {#if link.stale}
                              <span
                                class="nk-badge nk-badge-stale"
                                data-testid={`record-relation-stale-${link.target_record_uid}`}
                                data-stale="true"
                              >
                                {ft("tables.relation.stale_badge")}
                              </span>
                            {:else}
                              <span class="nk-relation-chip-label">
                                {link.display_label || link.target_record_uid}
                              </span>
                            {/if}
                            {#if canWrite}
                              <button
                                type="button"
                                class="nk-button nk-button-danger nk-btn-compact"
                                disabled={saving}
                                data-testid={`record-relation-unlink-${field.field_uid}-${link.target_record_uid}`}
                                onclick={() => void handleUnlinkRelation(field, link.target_record_uid)}
                              >
                                {ft("tables.relation.unlink_btn")}
                              </button>
                            {/if}
                          </li>
                        {/each}
                      </ul>
                    {/if}

                    {#if canWrite}
                      <div class="nk-inline-row">
                        <select
                          id={`rec-f-${field.field_uid}`}
                          class="nk-input"
                          disabled={saving}
                          aria-label={ft("tables.relation.select_label", { field: field.name })}
                          value={relationPickerDraft[field.field_uid] ?? ""}
                          data-testid={`record-relation-select-${field.field_uid}`}
                          onchange={(e) => handleRelationPickerChange(field.field_uid, e)}
                        >
                          <option value="">{ft("tables.relation.select_placeholder")}</option>
                          {#each candidates as cand (cand.record_uid)}
                            <option value={cand.record_uid}>{cand.label}</option>
                          {/each}
                        </select>
                        <button
                          type="button"
                          class="nk-button nk-button-primary"
                          disabled={saving || !(relationPickerDraft[field.field_uid] ?? "").trim()}
                          data-testid={`record-relation-add-btn-${field.field_uid}`}
                          onclick={() => void handleLinkRelation(field)}
                        >
                          {isSingleTargetRelation(field)
                            ? ft("tables.relation.set_link_btn")
                            : ft("tables.relation.add_link_btn")}
                        </button>
                      </div>
                    {/if}
                  </div>
                {:else if field.field_type === "lookup" || field.field_type === "rollup" || field.field_type === "formula"}
                  {@const derivedVal = detail.record.values[field.field_uid]}
                  {@const computedMeta = detail.record.computed_meta?.[field.field_uid]}
                  {@const computedStatus = getComputedStatus(derivedVal, computedMeta)}
                  {@const derivedRedacted =
                    computedStatus === "redacted" || isRedactedValue(derivedVal)}
                  {@const derivedErr = derivedRedacted
                    ? null
                    : getComputedError(derivedVal, computedMeta)}
                  {@const showDetailLastValid =
                    !derivedRedacted &&
                    computedStatus === "error" &&
                    hasLastValidValue(computedMeta)}
                  <div
                    class="nk-field nk-derived-field"
                    data-testid={`record-derived-field-${field.field_uid}`}
                    data-computed-status={computedStatus ?? undefined}
                  >
                    <div class="nk-derived-header">
                      <span class="nk-relation-field-label">{field.name}</span>
                      {#if !derivedRedacted && computedStatus === "stale"}
                        <span
                          class="nk-badge nk-badge-computed-stale"
                          data-computed-status="stale"
                          data-testid={`detail-computed-stale-${field.field_uid}`}
                        >
                          {computedMeta
                            ? ft("tables.computed.stale_with_seq", { seq: computedMeta.recalc_seq })
                            : ft("tables.computed.stale")}
                        </span>
                      {/if}
                    </div>
                    {#if derivedRedacted}
                      <span
                        class="nk-badge nk-badge-redacted"
                        data-testid={`record-detail-field-${field.field_uid}`}
                        data-redacted="true"
                        data-computed-status="redacted"
                      >
                        {ft("tables.sensitive.redacted")}
                      </span>
                    {:else if derivedErr}
                      <span
                        class="nk-badge nk-badge-stale"
                        data-testid={`record-detail-field-${field.field_uid}`}
                        data-derived-error={derivedErr.code}
                        title={derivedErr.message ?? derivedErr.code}
                      >
                        {formatDerivedErrorLabel(ft, derivedErr)}
                      </span>
                      {#if showDetailLastValid && computedMeta}
                        {@const lvFormatted = formatDerivedCellValue(
                          computedMeta.last_valid_value,
                          ft,
                        )}
                        {@const lvTime = formatComputedTimestamp(
                          computedMeta.last_valid_at_ms,
                          locale,
                        )}
                        <div
                          class="nk-computed-recovery"
                          data-testid={`detail-computed-last-valid-${field.field_uid}`}
                        >
                          <span>
                            {ft("tables.computed.last_valid_label", { value: lvFormatted })}
                          </span>
                          {#if lvTime}
                            <span
                              class="nk-computed-recovery-time"
                              data-testid={`detail-computed-last-valid-at-${field.field_uid}`}
                            >
                              {ft("tables.computed.last_valid_at_label", { time: lvTime })}
                            </span>
                          {/if}
                        </div>
                      {/if}
                    {:else}
                      {@const formattedDerived = formatDerivedValue(derivedVal, ft)}
                      <div
                        class="nk-derived-value"
                        data-testid={`record-detail-field-${field.field_uid}`}
                      >
                        {formattedDerived !== "" ? formattedDerived : ft("tables.derived.empty_value")}
                      </div>
                    {/if}
                  </div>
                {:else if isRedactedValue(detail.record.values[field.field_uid])}
                  <div class="nk-field nk-derived-field">
                    <span class="nk-relation-field-label">{field.name}</span>
                    <span
                      class="nk-badge nk-badge-redacted"
                      data-testid={`record-detail-field-${field.field_uid}`}
                      data-redacted="true"
                    >
                      {ft("tables.sensitive.redacted")}
                    </span>
                  </div>
                {:else}
                  {@const fieldReadonly = !canWrite || saving || isReadonlyField(field)}
                  {@const selectOpts = getSelectOptions(field)}
                  <div class="nk-field">
                    <label for={`rec-f-${field.field_uid}`}>
                      {field.name}
                      {#if field.is_required}
                        <span class="nk-required" aria-hidden="true">*</span>
                      {/if}
                    </label>
                    {#if field.field_type === "checkbox"}
                      <input
                        id={`rec-f-${field.field_uid}`}
                        type="checkbox"
                        disabled={fieldReadonly}
                        checked={fieldDrafts[field.field_uid] === "true"}
                        data-testid={`record-detail-field-${field.field_uid}`}
                        onchange={(e) => handleFieldCheckboxChange(field.field_uid, e)}
                      />
                    {:else if (field.field_type === "status" || field.field_type === "single_select") && selectOpts.length > 0}
                      <select
                        id={`rec-f-${field.field_uid}`}
                        class="nk-input"
                        disabled={fieldReadonly}
                        value={fieldDrafts[field.field_uid] ?? ""}
                        data-testid={`record-detail-field-${field.field_uid}`}
                        onchange={(e) => handleFieldTextInput(field.field_uid, e)}
                      >
                        <option value="">{ft("tables.select.none")}</option>
                        {#each selectOpts as opt (opt.id)}
                          <option value={opt.id}>{opt.label}</option>
                        {/each}
                      </select>
                    {:else}
                      <input
                        id={`rec-f-${field.field_uid}`}
                        class="nk-input"
                        type={field.field_type === "date" ? "date" : "text"}
                        disabled={fieldReadonly}
                        value={fieldDrafts[field.field_uid] ?? ""}
                        data-testid={`record-detail-field-${field.field_uid}`}
                        oninput={(e) => handleFieldTextInput(field.field_uid, e)}
                      />
                    {/if}
                  </div>
                {/if}
              {/each}

              {#if canWrite}
                <button
                  type="submit"
                  class="nk-button nk-button-primary"
                  disabled={saving}
                  data-testid="record-detail-save"
                >
                  {ft("tables.detail.save_btn")}
                </button>
              {/if}
            </form>

            <section class="nk-subsection" data-testid="record-attachments-section">
              <h3 class="nk-subsection-title">{ft("tables.detail.attachments_heading")}</h3>
              {#if detail.attachments.length === 0}
                <p class="nk-muted">{ft("tables.detail.attachments_empty")}</p>
              {:else}
                <ul class="nk-list" data-testid="record-attachments-list">
                  {#each detail.attachments as att (att.attachment_uid)}
                    <li class="nk-list-item" data-testid={`record-attachment-${att.file_uid}`}>
                      <a
                        class="nk-button-link"
                        href={`/api/v1/projects/${encodeURIComponent(projectUid)}/files/${encodeURIComponent(att.file_uid)}/download`}
                      >
                        {att.name}
                      </a>
                      <span class="nk-muted">{att.detected_mime}</span>
                    </li>
                  {/each}
                </ul>
              {/if}
              {#if canWrite}
                <div class="nk-inline-row">
                  <input
                    class="nk-input"
                    type="text"
                    aria-label={ft("tables.detail.attach_file_label")}
                    bind:value={attachFileUid}
                    placeholder={ft("tables.detail.attach_file_placeholder")}
                    data-testid="record-attach-file-input"
                  />
                  <button
                    type="button"
                    class="nk-button"
                    disabled={saving || !attachFileUid.trim()}
                    onclick={attachFile}
                    data-testid="record-attach-file-btn"
                  >
                    {ft("tables.detail.attach_file_btn")}
                  </button>
                </div>
              {/if}
            </section>
          {:else if activeTab === "links"}
            <h3 class="nk-subsection-title">{ft("tables.detail.linked_tasks_heading")}</h3>
            {#if detail.linked_tasks.length === 0}
              <p class="nk-muted">{ft("tables.detail.linked_tasks_empty")}</p>
            {:else}
              <ul class="nk-list" data-testid="record-linked-tasks-list">
                {#each detail.linked_tasks as tk (tk.link_uid)}
                  <li class="nk-link-row">
                    <button
                      type="button"
                      class="nk-button-link"
                      onclick={() => handleOpenLinkedTask(tk.task_uid)}
                      data-testid={`linked-task-${tk.task_uid}`}
                    >
                      {tk.title}
                    </button>
                    <div class="nk-row">
                      <span class="nk-badge">{tk.status}</span>
                      {#if canWrite}
                        <button
                          type="button"
                          class="nk-button nk-button-danger nk-btn-compact"
                          disabled={saving}
                          onclick={() => unlinkTask(tk.task_uid)}
                          data-testid={`unlink-task-${tk.task_uid}`}
                        >
                          {ft("tables.detail.unlink_task_btn")}
                        </button>
                      {/if}
                    </div>
                  </li>
                {/each}
              </ul>
            {/if}
            {#if canWrite}
              <div class="nk-inline-row">
                <input
                  class="nk-input"
                  type="text"
                  aria-label={ft("tables.detail.link_task_label")}
                  bind:value={linkTaskUid}
                  placeholder={ft("tables.detail.link_task_placeholder")}
                  data-testid="record-link-task-input"
                />
                <button
                  type="button"
                  class="nk-button nk-button-primary"
                  disabled={saving || !linkTaskUid.trim()}
                  onclick={linkTask}
                  data-testid="record-link-task-btn"
                >
                  {ft("tables.detail.link_task_btn")}
                </button>
              </div>
            {/if}
          {:else if activeTab === "comments"}
            {#if detail.comments.length === 0}
              <p class="nk-muted">{ft("tables.detail.comments_empty")}</p>
            {:else}
              <ul class="nk-list" data-testid="record-comments-list">
                {#each detail.comments as cm (cm.comment_uid)}
                  <li class="nk-comment-item" data-testid={`record-comment-${cm.comment_uid}`}>
                    <div class="nk-muted">{cm.author_uid}</div>
                    <div>{cm.body}</div>
                  </li>
                {/each}
              </ul>
            {/if}
            {#if canWrite}
              <div class="nk-field nk-comment-composer">
                <label for="nk-record-comment-input">{ft("tables.detail.comment_label")}</label>
                <textarea
                  id="nk-record-comment-input"
                  class="nk-input"
                  rows="3"
                  bind:value={commentDraft}
                  placeholder={ft("tables.detail.comment_placeholder")}
                  data-testid="record-comment-input"
                ></textarea>
                <div>
                  <button
                    type="button"
                    class="nk-button nk-button-primary"
                    disabled={saving || !commentDraft.trim()}
                    onclick={postComment}
                    data-testid="record-comment-submit"
                  >
                    {ft("tables.detail.comment_submit")}
                  </button>
                </div>
              </div>
            {/if}
          {:else if activeTab === "history"}
            {#if detail.history.length === 0}
              <p class="nk-muted">{ft("tables.detail.history_empty")}</p>
            {:else}
              <ul class="nk-list" data-testid="record-history-list">
                {#each detail.history as h (h.history_uid)}
                  <li class="nk-history-item" data-testid={`record-history-item-${h.version}`}>
                    <div class="nk-row">
                      <strong>
                        {ft("tables.detail.version_label", { version: h.version })} · {formatHistoryAction(h.action)}
                      </strong>
                      <span class="nk-muted">{h.actor_uid}</span>
                    </div>
                    {#if h.changed_fields.length > 0}
                      <div class="nk-muted">
                        {ft("tables.detail.history_fields", { fields: formatChangedFields(h.changed_fields) })}
                      </div>
                    {/if}
                  </li>
                {/each}
              </ul>
            {/if}
          {/if}
        </div>
      {/if}
    {/if}
  </div>
{/if}

<style>
  .nk-record-drawer {
    position: fixed;
    top: 0;
    right: 0;
    width: min(34rem, 100vw);
    height: 100dvh;
    border-left: 1px solid var(--glass-border, var(--nk-border));
    border-radius: var(--nk-radius-xl, 22px) 0 0 var(--nk-radius-xl, 22px);
    display: flex;
    flex-direction: column;
    z-index: 86;
    padding: var(--nk-space-md, 1rem) 1.15rem;
    overflow-y: auto;
  }
  .nk-drawer-header {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: var(--nk-space-sm, 0.5rem);
    border-bottom: 1px solid var(--nk-border, #cbd5e1);
    padding-bottom: var(--nk-space-sm, 0.5rem);
    margin-bottom: var(--nk-space-sm, 0.5rem);
  }
  .nk-drawer-title {
    margin: 0;
    font-size: 1.15rem;
  }
  .nk-drawer-meta {
    display: flex;
    align-items: center;
    gap: 0.4rem;
    margin-top: 0.25rem;
  }
  .nk-drawer-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--nk-space-xs, 0.25rem);
  }
  .nk-deeplink-bar {
    display: flex;
    align-items: center;
    gap: 0.45rem;
    padding: 0.4rem 0.6rem;
    background: var(--nk-surface-subtle, #f1f5f9);
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: var(--nk-radius, 8px);
    margin-bottom: var(--nk-space-sm, 0.5rem);
    font-size: 0.85rem;
  }
  .nk-deeplink-code {
    font-family: var(--nk-font-mono, monospace);
    color: var(--nk-text, #0f172a);
    word-break: break-all;
    font-size: 0.8rem;
  }
  .nk-drawer-tabs {
    display: flex;
    flex-wrap: wrap;
    gap: var(--nk-space-xs, 0.25rem);
    border-bottom: 1px solid var(--nk-border, #cbd5e1);
    margin-bottom: var(--nk-space-md, 1rem);
  }
  .nk-drawer-tabs button {
    background: transparent;
    border: none;
    border-bottom: 2px solid transparent;
    padding: 0.45rem 0.65rem;
    cursor: pointer;
    color: var(--nk-text-muted, #475569);
    font: inherit;
    font-size: 0.9rem;
  }
  .nk-drawer-tabs button.active {
    color: var(--nk-accent, #1d4ed8);
    border-bottom-color: var(--nk-accent, #1d4ed8);
    font-weight: 600;
  }
  .nk-subsection {
    margin-top: var(--nk-space-lg, 1.5rem);
    padding-top: var(--nk-space-md, 1rem);
    border-top: 1px solid var(--nk-border, #cbd5e1);
  }
  .nk-subsection-title {
    margin: 0 0 var(--nk-space-sm, 0.5rem);
    font-size: 1rem;
  }
  .nk-link-row,
  .nk-comment-item,
  .nk-history-item {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    padding: 0.55rem 0.65rem;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 10px;
    background: var(--nk-surface-subtle);
  }
  .nk-link-row {
    flex-direction: row;
    align-items: center;
    justify-content: space-between;
  }
  .nk-inline-row {
    display: flex;
    gap: var(--nk-space-xs, 0.25rem);
    margin-top: var(--nk-space-sm, 0.5rem);
  }
  .nk-inline-row .nk-input {
    flex: 1;
    min-width: 0;
  }
  .nk-badge {
    display: inline-block;
    padding: 0.1rem 0.45rem;
    border-radius: 999px;
    background: var(--nk-surface-subtle, #f1f5f9);
    border: 1px solid var(--nk-border, #cbd5e1);
    color: var(--nk-text, #0f172a);
    font-size: 0.78rem;
    font-weight: 600;
  }
  .nk-btn-compact {
    padding: 0.25rem 0.55rem;
    font-size: 0.82rem;
  }
  .nk-required {
    color: var(--nk-danger, #b91c1c);
    margin-left: 0.15rem;
  }
  .nk-comment-composer {
    margin-top: var(--nk-space-md, 1rem);
  }
  .nk-denied-detail {
    margin: 0.35rem 0 0;
  }
  .nk-relation-field {
    padding: 0.55rem 0.65rem;
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: var(--nk-radius, 8px);
    background: var(--nk-surface-subtle, #f8fafc);
  }
  .nk-relation-field-label {
    font-weight: 600;
    font-size: 0.9rem;
    color: var(--nk-text, #0f172a);
  }
  .nk-relation-empty {
    margin: 0.25rem 0;
    font-size: 0.85rem;
  }
  .nk-relation-chips {
    list-style: none;
    padding: 0;
    margin: 0.35rem 0 0;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }
  .nk-relation-chip {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.45rem;
    padding: 0.35rem 0.5rem;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 10px;
    background: var(--nk-surface-subtle);
  }
  .nk-relation-chip-label {
    font-size: 0.9rem;
    color: var(--nk-text);
    word-break: break-word;
  }
  .nk-badge-stale {
    background: var(--nk-danger-bg);
    border-color: var(--nk-danger-border, var(--nk-danger));
    color: var(--nk-danger);
  }
  .nk-badge-redacted {
    background: var(--nk-surface-subtle);
    border-color: var(--nk-hairline, var(--nk-border));
    color: var(--nk-text-muted);
  }
  .nk-derived-field {
    padding: 0.5rem 0.65rem;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 10px;
    background: var(--nk-surface-subtle);
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 0.3rem;
  }
  .nk-derived-value {
    font-size: 0.92rem;
    color: var(--nk-text);
    word-break: break-word;
  }
  .nk-derived-header {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.4rem;
    width: 100%;
  }
  .nk-badge-computed-stale {
    background: var(--nk-warning-bg);
    border-color: var(--nk-warning-border, var(--nk-warning));
    color: var(--nk-warning);
  }
  .nk-computed-recovery {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem;
    padding: 0.3rem 0.5rem;
    border-radius: 8px;
    background: var(--nk-accent-soft);
    border: 1px solid color-mix(in srgb, var(--nk-accent) 40%, transparent);
    color: var(--nk-accent);
    font-size: 0.82rem;
  }
  .nk-computed-recovery-time {
    color: var(--nk-text-muted);
  }
</style>

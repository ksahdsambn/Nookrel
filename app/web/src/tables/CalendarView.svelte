<!--
  T073: Structured Table Calendar View — single date or start/end range,
  month/week switching, unscheduled records sidebar, drag-and-drop & quick-edit reschedule
  with strict `end < start` rejection and Viewer read-only enforcement.
  Zero hardcoded UI strings: every label resolves through `ft(...)`.
-->
<script lang="ts">
  import { apiRequest, type ApiError } from "../api/client";
  import type {
    CalendarEventItem,
    CalendarUnscheduledItem,
    CalendarViewPayload,
    FieldDef,
    FilterGroup,
    RecordItem,
    Translator,
  } from "./types";

  let {
    ft,
    projectUid,
    tableUid,
    fields,
    viewUid = null,
    activeFilter = null,
    startFieldUid = null,
    endFieldUid = null,
    defaultMode = "month",
    refreshVersion = 0,
    onConfigChange,
    onRecordRescheduled,
    onOpenRecordDetail,
  }: {
    ft: Translator;
    projectUid: string;
    tableUid: string;
    fields: FieldDef[];
    viewUid?: string | null;
    activeFilter?: FilterGroup | null;
    startFieldUid?: string | null;
    endFieldUid?: string | null;
    defaultMode?: "month" | "week";
    refreshVersion?: number;
    onConfigChange?: (config: {
      start_field_uid: string;
      end_field_uid: string | null;
      default_mode: "month" | "week";
    }) => void;
    onRecordRescheduled?: (record: RecordItem) => void;
    onOpenRecordDetail: (recordUid: string) => void;
  } = $props();

  const WEEKDAY_KEYS = [
    "tables.calendar.weekday.mon",
    "tables.calendar.weekday.tue",
    "tables.calendar.weekday.wed",
    "tables.calendar.weekday.thu",
    "tables.calendar.weekday.fri",
    "tables.calendar.weekday.sat",
    "tables.calendar.weekday.sun",
  ] as const;

  const dateFields = $derived(
    fields.filter((f) => f.field_type === "date" || f.field_type === "datetime"),
  );

  function todayUtcIso(): string {
    return new Date().toISOString().slice(0, 10);
  }

  function parseIsoUtc(iso: string): Date {
    const parts = iso.slice(0, 10).split("-").map((v) => Number.parseInt(v, 10));
    const y = Number.isFinite(parts[0]) ? parts[0]! : 2026;
    const m = Number.isFinite(parts[1]) ? parts[1]! : 1;
    const d = Number.isFinite(parts[2]) ? parts[2]! : 1;
    return new Date(Date.UTC(y, m - 1, d));
  }

  function addDaysIso(iso: string, days: number): string {
    const dt = parseIsoUtc(iso);
    dt.setUTCDate(dt.getUTCDate() + days);
    return dt.toISOString().slice(0, 10);
  }

  function diffDaysIso(startIso: string, endIso: string): number {
    const a = parseIsoUtc(startIso).getTime();
    const b = parseIsoUtc(endIso).getTime();
    const diff = Math.round((b - a) / 86400000);
    return diff > 0 ? diff : 0;
  }

  function computeWindow(
    isoAnchor: string,
    calMode: "month" | "week",
  ): { start: string; end: string; leadingBlanks: number; days: string[] } {
    const base = parseIsoUtc(isoAnchor);
    let startDt: Date;
    let endDt: Date;
    let leadingBlanks = 0;
    if (calMode === "week") {
      const dow = (base.getUTCDay() + 6) % 7;
      startDt = new Date(
        Date.UTC(base.getUTCFullYear(), base.getUTCMonth(), base.getUTCDate() - dow),
      );
      endDt = new Date(
        Date.UTC(startDt.getUTCFullYear(), startDt.getUTCMonth(), startDt.getUTCDate() + 6),
      );
    } else {
      startDt = new Date(Date.UTC(base.getUTCFullYear(), base.getUTCMonth(), 1));
      endDt = new Date(Date.UTC(base.getUTCFullYear(), base.getUTCMonth() + 1, 0));
      leadingBlanks = (startDt.getUTCDay() + 6) % 7;
    }
    const days: string[] = [];
    const cur = new Date(startDt.getTime());
    while (cur <= endDt) {
      days.push(cur.toISOString().slice(0, 10));
      cur.setUTCDate(cur.getUTCDate() + 1);
    }
    return {
      start: startDt.toISOString().slice(0, 10),
      end: endDt.toISOString().slice(0, 10),
      leadingBlanks,
      days,
    };
  }

  function hasFilterConditions(group: FilterGroup | null | undefined): boolean {
    if (!group || !Array.isArray(group.nodes)) return false;
    for (const node of group.nodes) {
      if (node.kind === "condition") return true;
      if (hasFilterConditions(node)) return true;
    }
    return false;
  }

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      return ft((err as ApiError).message_id);
    }
    return ft("system.error.internal");
  }

  function unwrapCalendarPayload(
    raw: CalendarViewPayload | { calendar?: CalendarViewPayload },
  ): CalendarViewPayload {
    if (raw && typeof raw === "object" && "calendar" in raw && raw.calendar) {
      return raw.calendar;
    }
    return raw as CalendarViewPayload;
  }

  let mode = $state<"month" | "week">("month");
  let selectedStartFieldUid = $state("");
  let selectedEndFieldUid = $state("");
  let anchorDate = $state(todayUtcIso());

  let payload = $state<CalendarViewPayload | null>(null);
  let loading = $state(false);
  let submitting = $state(false);
  let errorMsg = $state<string | null>(null);

  let draggingItem = $state<{
    record_uid: string;
    version: number;
    spanDays: number;
  } | null>(null);
  let dragOverDay = $state<string | null>(null);

  let rescheduleTarget = $state<{
    record_uid: string;
    version: number;
    title: string;
    start: string;
    end: string;
  } | null>(null);

  let requestSeq = 0;
  let lastLoadedKey = "";
  let lastPropStart: string | undefined;
  let lastPropEnd: string | undefined;
  let lastPropMode: ("month" | "week") | undefined;

  const windowInfo = $derived(computeWindow(anchorDate, mode));

  const displayStartFieldUid = $derived(
    selectedStartFieldUid || payload?.start_field_uid || dateFields[0]?.field_uid || "",
  );

  const displayEndFieldUid = $derived(
    selectedEndFieldUid && selectedEndFieldUid !== displayStartFieldUid ? selectedEndFieldUid : "",
  );

  const leadingBlankIndices = $derived(
    Array.from({ length: windowInfo.leadingBlanks }, (_, idx) => idx),
  );

  $effect(() => {
    const nextStart = startFieldUid ?? "";
    if (nextStart !== lastPropStart) {
      lastPropStart = nextStart;
      selectedStartFieldUid = nextStart;
    }
  });

  $effect(() => {
    const nextEnd = endFieldUid ?? "";
    if (nextEnd !== lastPropEnd) {
      lastPropEnd = nextEnd;
      selectedEndFieldUid = nextEnd;
    }
  });

  $effect(() => {
    const nextMode: "month" | "week" = defaultMode === "week" ? "week" : "month";
    if (nextMode !== lastPropMode) {
      lastPropMode = nextMode;
      mode = nextMode;
    }
  });

  function emitConfigChange(
    nextStart: string,
    nextEnd: string,
    nextMode: "month" | "week",
  ): void {
    const cleanEnd = nextEnd && nextEnd !== nextStart ? nextEnd : null;
    onConfigChange?.({
      start_field_uid: nextStart,
      end_field_uid: cleanEnd,
      default_mode: nextMode,
    });
  }

  function buildQueryKey(
    pUid: string,
    tUid: string,
    vUid: string | null,
    sUid: string,
    eUid: string,
    calMode: "month" | "week",
    rangeStart: string,
    rangeEnd: string,
    filterJson: string,
    rev: number,
  ): string {
    return `${pUid}|${tUid}|${vUid ?? ""}|${sUid}|${eUid}|${calMode}|${rangeStart}|${rangeEnd}|${filterJson}|${rev}`;
  }

  async function loadCalendar(force = false): Promise<void> {
    if (dateFields.length === 0) {
      payload = null;
      errorMsg = null;
      loading = false;
      lastLoadedKey = "";
      return;
    }

    const effectiveFilter = hasFilterConditions(activeFilter) ? activeFilter : null;
    const filterJson = effectiveFilter ? JSON.stringify(effectiveFilter) : "";
    const reqStart =
      selectedStartFieldUid && dateFields.some((f) => f.field_uid === selectedStartFieldUid)
        ? selectedStartFieldUid
        : "";
    const reqEnd =
      selectedEndFieldUid &&
      selectedEndFieldUid !== reqStart &&
      dateFields.some((f) => f.field_uid === selectedEndFieldUid)
        ? selectedEndFieldUid
        : "";
    const candidateKey = buildQueryKey(
      projectUid,
      tableUid,
      viewUid,
      reqStart,
      reqEnd,
      mode,
      windowInfo.start,
      windowInfo.end,
      filterJson,
      refreshVersion,
    );
    if (!force && reqStart && candidateKey === lastLoadedKey) {
      return;
    }

    const seq = ++requestSeq;
    loading = true;
    errorMsg = null;
    try {
      const raw = await apiRequest<CalendarViewPayload | { calendar?: CalendarViewPayload }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/views/calendar/query`,
        {
          method: "POST",
          csrf: true,
          body: {
            view_uid: viewUid,
            start_field_uid: reqStart || null,
            end_field_uid: reqEnd || null,
            mode,
            range_start: windowInfo.start,
            range_end: windowInfo.end,
            filter: effectiveFilter,
          },
        },
      );
      if (seq !== requestSeq) return;
      const resolved = unwrapCalendarPayload(raw);
      payload = resolved;
      const resolvedStart = resolved.start_field_uid || reqStart;
      const resolvedEnd = resolved.end_field_uid ?? "";
      lastLoadedKey = buildQueryKey(
        projectUid,
        tableUid,
        viewUid,
        resolvedStart,
        resolvedEnd,
        mode,
        windowInfo.start,
        windowInfo.end,
        filterJson,
        refreshVersion,
      );
      if (!selectedStartFieldUid && resolvedStart) {
        selectedStartFieldUid = resolvedStart;
        lastPropStart = resolvedStart;
        emitConfigChange(resolvedStart, selectedEndFieldUid || resolvedEnd, mode);
      }
      if (!selectedEndFieldUid && resolvedEnd && !lastPropEnd) {
        selectedEndFieldUid = resolvedEnd;
        lastPropEnd = resolvedEnd;
      }
    } catch (err) {
      if (seq !== requestSeq) return;
      payload = null;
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
    void mode;
    void anchorDate;
    void selectedStartFieldUid;
    void selectedEndFieldUid;
    void JSON.stringify(activeFilter);
    void dateFields.map((f) => f.field_uid).join(",");
    void refreshVersion;
    void loadCalendar(false);
  });

  function shiftRange(delta: number): void {
    const dt = parseIsoUtc(anchorDate);
    if (mode === "week") {
      dt.setUTCDate(dt.getUTCDate() + delta * 7);
    } else {
      dt.setUTCMonth(dt.getUTCMonth() + delta);
    }
    anchorDate = dt.toISOString().slice(0, 10);
  }

  function jumpToday(): void {
    anchorDate = todayUtcIso();
  }

  function handleModeChange(nextMode: "month" | "week"): void {
    if (mode === nextMode) return;
    mode = nextMode;
    lastLoadedKey = "";
    emitConfigChange(displayStartFieldUid, displayEndFieldUid, nextMode);
  }

  function handleStartFieldChange(ev: Event): void {
    const nextStart = (ev.currentTarget as HTMLSelectElement).value;
    selectedStartFieldUid = nextStart;
    if (selectedEndFieldUid === nextStart) {
      selectedEndFieldUid = "";
    }
    lastLoadedKey = "";
    rescheduleTarget = null;
    emitConfigChange(nextStart, selectedEndFieldUid, mode);
  }

  function handleEndFieldChange(ev: Event): void {
    const nextEnd = (ev.currentTarget as HTMLSelectElement).value;
    selectedEndFieldUid = nextEnd === displayStartFieldUid ? "" : nextEnd;
    lastLoadedKey = "";
    rescheduleTarget = null;
    emitConfigChange(displayStartFieldUid, selectedEndFieldUid, mode);
  }

  function eventsForDay(dayIso: string): CalendarEventItem[] {
    if (!payload) return [];
    return payload.events.filter((ev) => {
      const s = ev.start_date.slice(0, 10);
      const e = (ev.end_date || ev.start_date).slice(0, 10);
      return s <= dayIso && e >= dayIso;
    });
  }

  function openEventReschedule(ev: CalendarEventItem): void {
    errorMsg = null;
    const s = ev.start_date.slice(0, 10);
    const e = (ev.end_date || ev.start_date).slice(0, 10);
    rescheduleTarget = {
      record_uid: ev.record_uid,
      version: ev.version,
      title: ev.title,
      start: s,
      end: e,
    };
  }

  function openUnscheduledReschedule(item: CalendarUnscheduledItem): void {
    errorMsg = null;
    rescheduleTarget = {
      record_uid: item.record_uid,
      version: item.version,
      title: item.title,
      start: anchorDate,
      end: anchorDate,
    };
  }

  function closeReschedulePanel(): void {
    rescheduleTarget = null;
    errorMsg = null;
  }

  function handleOpenTargetDetail(): void {
    if (!rescheduleTarget) return;
    onOpenRecordDetail(rescheduleTarget.record_uid);
  }

  function findDraggableByRecordUid(
    recordUid: string,
  ): { record_uid: string; version: number; spanDays: number } | null {
    if (!payload) return null;
    const ev = payload.events.find((x) => x.record_uid === recordUid);
    if (ev) {
      const s = ev.start_date.slice(0, 10);
      const e = (ev.end_date || ev.start_date).slice(0, 10);
      return {
        record_uid: ev.record_uid,
        version: ev.version,
        spanDays: diffDaysIso(s, e),
      };
    }
    const uns = payload.unscheduled_records.find((x) => x.record_uid === recordUid);
    if (uns) {
      return {
        record_uid: uns.record_uid,
        version: uns.version,
        spanDays: 0,
      };
    }
    return null;
  }

  function handleEventDragStart(ev: DragEvent, item: CalendarEventItem): void {
    if (!payload?.can_reschedule) {
      ev.preventDefault();
      return;
    }
    const s = item.start_date.slice(0, 10);
    const e = (item.end_date || item.start_date).slice(0, 10);
    draggingItem = {
      record_uid: item.record_uid,
      version: item.version,
      spanDays: diffDaysIso(s, e),
    };
    if (ev.dataTransfer) {
      ev.dataTransfer.effectAllowed = "move";
      ev.dataTransfer.setData("text/plain", item.record_uid);
    }
  }

  function handleUnscheduledDragStart(ev: DragEvent, item: CalendarUnscheduledItem): void {
    if (!payload?.can_reschedule) {
      ev.preventDefault();
      return;
    }
    draggingItem = {
      record_uid: item.record_uid,
      version: item.version,
      spanDays: 0,
    };
    if (ev.dataTransfer) {
      ev.dataTransfer.effectAllowed = "move";
      ev.dataTransfer.setData("text/plain", item.record_uid);
    }
  }

  function handleDragEnd(): void {
    draggingItem = null;
    dragOverDay = null;
  }

  function handleDayDragOver(ev: DragEvent, dayIso: string): void {
    if (!payload?.can_reschedule) return;
    ev.preventDefault();
    if (ev.dataTransfer) {
      ev.dataTransfer.dropEffect = "move";
    }
    if (dragOverDay !== dayIso) {
      dragOverDay = dayIso;
    }
  }

  function handleDayDragLeave(ev: DragEvent, dayIso: string): void {
    const current = ev.currentTarget as HTMLElement | null;
    const related = ev.relatedTarget as Node | null;
    if (current && related && current.contains(related)) return;
    if (dragOverDay === dayIso) {
      dragOverDay = null;
    }
  }

  function handleDayDrop(ev: DragEvent, dayIso: string): void {
    ev.preventDefault();
    dragOverDay = null;
    if (!payload?.can_reschedule) return;
    const transferredUid = ev.dataTransfer?.getData("text/plain") ?? "";
    const item =
      draggingItem ?? (transferredUid ? findDraggableByRecordUid(transferredUid) : null);
    draggingItem = null;
    if (!item) return;
    const targetEnd = payload.end_field_uid ? addDaysIso(dayIso, item.spanDays) : null;
    void submitReschedule(item.record_uid, item.version, dayIso, targetEnd);
  }

  async function submitReschedule(
    recordUid: string,
    version: number,
    newStart: string,
    newEnd: string | null,
  ): Promise<void> {
    if (!payload || !payload.can_reschedule || submitting) return;
    const trimmedStart = newStart.trim();
    const trimmedEnd = newEnd ? newEnd.trim() : "";
    if (!trimmedStart) {
      errorMsg = ft("table.calendar.invalid_date_value");
      return;
    }
    if (payload.end_field_uid && trimmedEnd && trimmedEnd < trimmedStart) {
      errorMsg = ft("table.calendar.end_before_start");
      return;
    }
    submitting = true;
    errorMsg = null;
    try {
      const res = await apiRequest<{ record: RecordItem }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/views/calendar/reschedule`,
        {
          method: "POST",
          csrf: true,
          body: {
            record_uid: recordUid,
            start_field_uid: payload.start_field_uid,
            end_field_uid: payload.end_field_uid,
            start_date: trimmedStart,
            end_date: payload.end_field_uid ? (trimmedEnd || null) : null,
            expected_version: version,
          },
        },
      );
      if (res && res.record) {
        onRecordRescheduled?.(res.record);
      }
      rescheduleTarget = null;
      await loadCalendar(true);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      submitting = false;
    }
  }

  function handleRescheduleSubmit(ev: SubmitEvent): void {
    ev.preventDefault();
    if (!rescheduleTarget || !payload) return;
    void submitReschedule(
      rescheduleTarget.record_uid,
      rescheduleTarget.version,
      rescheduleTarget.start,
      payload.end_field_uid ? rescheduleTarget.end : null,
    );
  }
</script>

<section
  class="nk-calendar-wrap"
  aria-label={ft("tables.view.calendar")}
  data-testid="table-calendar-view"
>
  <header class="nk-cal-toolbar">
    <div class="nk-cal-group">
      <button
        type="button"
        class="nk-button"
        data-testid="calendar-prev-btn"
        onclick={() => shiftRange(-1)}
      >
        {ft("tables.calendar.prev_btn")}
      </button>
      <button
        type="button"
        class="nk-button"
        data-testid="calendar-today-btn"
        onclick={jumpToday}
      >
        {ft("tables.calendar.today_btn")}
      </button>
      <button
        type="button"
        class="nk-button"
        data-testid="calendar-next-btn"
        onclick={() => shiftRange(1)}
      >
        {ft("tables.calendar.next_btn")}
      </button>
      <strong class="nk-cal-range" data-testid="calendar-range-label">
        {ft("tables.calendar.range_label", { start: windowInfo.start, end: windowInfo.end })}
      </strong>
    </div>

    <div class="nk-cal-group">
      <div class="nk-cal-mode-group" role="group" aria-label={ft("tables.view.calendar")}>
        <button
          type="button"
          class={`nk-button ${mode === "month" ? "nk-button-primary" : ""}`}
          aria-pressed={mode === "month"}
          data-testid="calendar-mode-month-btn"
          onclick={() => handleModeChange("month")}
        >
          {ft("tables.calendar.mode.month")}
        </button>
        <button
          type="button"
          class={`nk-button ${mode === "week" ? "nk-button-primary" : ""}`}
          aria-pressed={mode === "week"}
          data-testid="calendar-mode-week-btn"
          onclick={() => handleModeChange("week")}
        >
          {ft("tables.calendar.mode.week")}
        </button>
      </div>

      <label class="nk-cal-field-picker">
        <span class="nk-cal-label">{ft("tables.calendar.start_field_label")}</span>
        <select
          class="nk-input nk-cal-select"
          value={displayStartFieldUid}
          disabled={dateFields.length === 0 || submitting}
          data-testid="calendar-start-field-select"
          onchange={handleStartFieldChange}
        >
          {#each dateFields as f (f.field_uid)}
            <option value={f.field_uid}>{f.name}</option>
          {/each}
        </select>
      </label>

      <label class="nk-cal-field-picker">
        <span class="nk-cal-label">{ft("tables.calendar.end_field_label")}</span>
        <select
          class="nk-input nk-cal-select"
          value={displayEndFieldUid}
          disabled={dateFields.length === 0 || submitting}
          data-testid="calendar-end-field-select"
          onchange={handleEndFieldChange}
        >
          <option value="">{ft("tables.calendar.single_date_option")}</option>
          {#each dateFields as f (f.field_uid)}
            {#if f.field_uid !== displayStartFieldUid}
              <option value={f.field_uid}>{f.name}</option>
            {/if}
          {/each}
        </select>
      </label>
    </div>
  </header>

  {#if payload && !payload.can_reschedule}
    <div class="nk-muted nk-cal-readonly" data-testid="calendar-readonly-notice">
      {ft("tables.calendar.readonly_notice")}
    </div>
  {/if}

  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="calendar-error">{errorMsg}</div>
  {/if}

  {#if rescheduleTarget && payload}
    <form
      class="nk-reschedule-panel"
      aria-label={ft("tables.calendar.reschedule_panel_label")}
      novalidate
      data-testid="calendar-reschedule-panel"
      onsubmit={handleRescheduleSubmit}
    >
      <div class="nk-reschedule-header">
        <strong data-testid="calendar-reschedule-title">{rescheduleTarget.title}</strong>
        <button
          type="button"
          class="nk-button"
          data-testid="calendar-open-detail-btn"
          onclick={handleOpenTargetDetail}
        >
          {ft("tables.detail.open_btn")}
        </button>
      </div>

      <div class="nk-reschedule-fields">
        <label class="nk-reschedule-field">
          <span>{ft("tables.calendar.start_date_label")}</span>
          <input
            type="date"
            class="nk-input"
            disabled={!payload.can_reschedule || submitting}
            data-testid="calendar-reschedule-start-input"
            bind:value={rescheduleTarget.start}
          />
        </label>

        {#if payload.end_field_uid}
          <label class="nk-reschedule-field">
            <span>{ft("tables.calendar.end_date_label")}</span>
            <input
              type="date"
              class="nk-input"
              disabled={!payload.can_reschedule || submitting}
              data-testid="calendar-reschedule-end-input"
              bind:value={rescheduleTarget.end}
            />
          </label>
        {/if}

        <div class="nk-reschedule-actions">
          <button
            type="submit"
            class="nk-button nk-button-primary"
            disabled={!payload.can_reschedule || submitting}
            data-testid="calendar-reschedule-save-btn"
          >
            {ft("tables.field_save_btn")}
          </button>
          <button
            type="button"
            class="nk-button"
            disabled={submitting}
            data-testid="calendar-reschedule-cancel-btn"
            onclick={closeReschedulePanel}
          >
            {ft("tables.field_cancel_btn")}
          </button>
        </div>
      </div>
    </form>
  {/if}

  {#if loading && !payload}
    <p class="nk-muted">{ft("tables.detail.loading")}</p>
  {:else if dateFields.length === 0}
    <p class="nk-muted" data-testid="calendar-no-date-field">
      {ft("tables.calendar.no_date_field")}
    </p>
  {:else if payload}
    <div class="nk-cal-layout">
      <div
        class="nk-cal-grid-wrap"
        role="region"
        aria-label={ft("tables.calendar.grid_label")}
      >
        <div class="nk-cal-weekdays" aria-hidden="true">
          {#each WEEKDAY_KEYS as wk (wk)}
            <div class="nk-cal-weekday">{ft(wk)}</div>
          {/each}
        </div>

        <div class="nk-cal-grid" data-calendar-mode={mode}>
          {#each leadingBlankIndices as idx (idx)}
            <div class="nk-cal-day nk-cal-day-blank" aria-hidden="true"></div>
          {/each}

          {#each windowInfo.days as dayIso (dayIso)}
            {@const dayEvents = eventsForDay(dayIso)}
            <div
              class="nk-cal-day"
              class:is-drag-over={dragOverDay === dayIso}
              role="group"
              aria-label={dayIso}
              data-testid={`calendar-day-${dayIso}`}
              ondragover={(e) => handleDayDragOver(e, dayIso)}
              ondragleave={(e) => handleDayDragLeave(e, dayIso)}
              ondrop={(e) => handleDayDrop(e, dayIso)}
            >
              <div class="nk-cal-day-num">{dayIso}</div>
              <div class="nk-cal-day-events">
                {#each dayEvents as ev (ev.record_uid)}
                  <button
                    type="button"
                    class="nk-cal-event"
                    class:is-draggable={payload.can_reschedule}
                    draggable={payload.can_reschedule}
                    data-can-reschedule={payload.can_reschedule ? "true" : "false"}
                    data-start-date={ev.start_date.slice(0, 10)}
                    data-end-date={(ev.end_date || ev.start_date).slice(0, 10)}
                    data-testid={`calendar-event-${ev.record_uid}`}
                    ondragstart={(e) => handleEventDragStart(e, ev)}
                    ondragend={handleDragEnd}
                    onclick={() => openEventReschedule(ev)}
                  >
                    <span class="nk-cal-event-title">{ev.title}</span>
                  </button>
                {/each}
              </div>
            </div>
          {/each}
        </div>
      </div>

      <aside
        class="nk-cal-unscheduled"
        aria-label={ft("tables.calendar.unscheduled_heading", { count: payload.unscheduled_records.length })}
        data-testid="calendar-unscheduled-list"
      >
        <h4 class="nk-cal-unscheduled-heading">
          {ft("tables.calendar.unscheduled_heading", { count: payload.unscheduled_records.length })}
        </h4>
        {#if payload.unscheduled_records.length === 0}
          <p class="nk-muted nk-cal-unscheduled-empty">{ft("tables.calendar.unscheduled_empty")}</p>
        {:else}
          <ul class="nk-cal-unscheduled-ul">
            {#each payload.unscheduled_records as item (item.record_uid)}
              <li
                class="nk-unscheduled-item"
                class:is-draggable={payload.can_reschedule}
                draggable={payload.can_reschedule}
                data-can-reschedule={payload.can_reschedule ? "true" : "false"}
                data-testid={`calendar-unscheduled-${item.record_uid}`}
                ondragstart={(e) => handleUnscheduledDragStart(e, item)}
                ondragend={handleDragEnd}
              >
                <span class="nk-unscheduled-title">{item.title}</span>
                {#if payload.can_reschedule}
                  <button
                    type="button"
                    class="nk-button nk-cal-mini-btn"
                    data-testid={`calendar-schedule-btn-${item.record_uid}`}
                    onclick={() => openUnscheduledReschedule(item)}
                  >
                    {ft("tables.calendar.schedule_btn")}
                  </button>
                {:else}
                  <button
                    type="button"
                    class="nk-button nk-cal-mini-btn"
                    data-testid={`calendar-unscheduled-detail-${item.record_uid}`}
                    onclick={() => onOpenRecordDetail(item.record_uid)}
                  >
                    {ft("tables.detail.open_btn")}
                  </button>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
      </aside>
    </div>
  {/if}
</section>

<style>
  .nk-calendar-wrap {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }
  .nk-cal-toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
  }
  .nk-cal-group {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.45rem;
  }
  .nk-cal-mode-group {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
  }
  .nk-cal-range {
    font-size: 0.92rem;
    font-variant-numeric: tabular-nums;
  }
  .nk-cal-field-picker {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
  }
  .nk-cal-label {
    font-size: 0.85rem;
    font-weight: 600;
  }
  .nk-cal-select {
    width: auto;
    min-width: 8.5rem;
    max-width: 13rem;
    padding: 0.3rem 0.5rem;
  }
  .nk-cal-readonly {
    font-size: 0.875rem;
  }
  .nk-reschedule-panel {
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
    padding: 0.65rem 0.8rem;
    background: var(--nk-surface-subtle, #f8fafc);
    border: 1px solid var(--nk-border, #cbd5e1);
    border-radius: 8px;
  }
  .nk-reschedule-header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
  }
  .nk-reschedule-fields {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: 0.6rem;
  }
  .nk-reschedule-field {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
    font-size: 0.85rem;
  }
  .nk-reschedule-actions {
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
  }
  .nk-cal-layout {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 16rem;
    gap: 0.75rem;
    align-items: start;
  }
  @media (max-width: 960px) {
    .nk-cal-layout {
      grid-template-columns: 1fr;
    }
  }
  .nk-cal-grid-wrap {
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
  }
  .nk-cal-weekdays,
  .nk-cal-grid {
    display: grid;
    grid-template-columns: repeat(7, minmax(0, 1fr));
    gap: 0.3rem;
  }
  .nk-cal-weekday {
    text-align: center;
    font-size: 0.8rem;
    font-weight: 600;
    color: var(--nk-text-muted, #4b5563);
    padding: 0.2rem 0;
  }
  .nk-cal-day {
    min-height: 5.5rem;
    background: transparent;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 10px;
    padding: 0.35rem;
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
  }
  .nk-cal-day-blank {
    background: var(--nk-surface-subtle);
    border-style: dashed;
    min-height: 5.5rem;
    opacity: 0.5;
  }
  .nk-cal-day.is-drag-over {
    border-color: var(--nk-accent, #1d4ed8);
    box-shadow: 0 0 0 2px rgba(29, 78, 216, 0.2);
  }
  .nk-cal-day-num {
    font-size: 0.75rem;
    font-variant-numeric: tabular-nums;
    color: var(--nk-text-muted, #4b5563);
  }
  .nk-cal-day-events {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
  }
  .nk-cal-event {
    width: 100%;
    text-align: left;
    background: var(--nk-surface-subtle, #eff6ff);
    color: var(--nk-text, #0f172a);
    border: 1px solid var(--nk-border, #bfdbfe);
    border-left: 3px solid var(--nk-accent, #1d4ed8);
    border-radius: 4px;
    padding: 0.22rem 0.38rem;
    font-size: 0.8rem;
    font-weight: 500;
    cursor: pointer;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .nk-cal-event.is-draggable {
    cursor: grab;
  }
  .nk-cal-event:hover {
    border-color: var(--nk-accent, #1d4ed8);
  }
  .nk-cal-event-title {
    pointer-events: none;
  }
  .nk-cal-grid-wrap {
    padding: 0.75rem;
    background: var(--nk-surface-subtle);
    border: 1px solid var(--glass-border, var(--nk-hairline));
    border-radius: var(--nk-radius-lg, 18px);
  }
  .nk-cal-unscheduled {
    background: var(--nk-surface-subtle);
    border: 1px solid var(--glass-border, var(--nk-hairline));
    border-radius: var(--nk-radius-lg, 18px);
    padding: 0.75rem;
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
  }
  .nk-cal-unscheduled-heading {
    margin: 0;
    font-size: 0.92rem;
  }
  .nk-cal-unscheduled-empty {
    margin: 0;
    font-size: 0.85rem;
  }
  .nk-cal-unscheduled-ul {
    list-style: none;
    padding: 0;
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }
  .nk-unscheduled-item {
    background: var(--nk-surface-subtle);
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 10px;
    padding: 0.4rem 0.55rem;
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 0.4rem;
  }
  .nk-unscheduled-item.is-draggable {
    cursor: grab;
    user-select: none;
  }
  .nk-unscheduled-title {
    font-size: 0.88rem;
    font-weight: 500;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    pointer-events: none;
    user-select: none;
  }
  .nk-cal-mini-btn {
    padding: 0.15rem 0.45rem;
    font-size: 0.78rem;
    flex-shrink: 0;
  }
</style>

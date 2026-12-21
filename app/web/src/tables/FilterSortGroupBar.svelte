<!--
  T069: Filter Condition Groups (AND/OR nested, include/exclude, empty, relative dates, $me)
  + Multi-Level Sort & Nested Group Builder (with optional T071 view switcher props).
  Zero hardcoded UI strings: every label resolves through `ft(...)`.
-->
<script lang="ts">
  import type {
    FieldDef,
    FilterCondition,
    FilterGroup,
    FilterLogic,
    FilterNode,
    FilterOperator,
    GroupLevelSpec,
    RelativeDatePreset,
    SortSpec,
    TableViewItem,
    TableViewScope,
    TableViewType,
    Translator,
  } from "./types";

  interface SelectOption {
    id: string;
    label: string;
  }

  let {
    ft,
    tableUid = "",
    fields,
    filter,
    sorts,
    groups,
    totalMatched = null,
    busy = false,
    views = [],
    activeView = null,
    canWrite = false,
    isProjectAdmin = false,
    onQueryParamsChanged,
    onSelectView,
    onCreateView,
    onSaveViewConfig,
    onDuplicateView,
    onRenameView,
    onSetDefaultView,
    onToggleFavoriteView,
    onOpenBatchUpdate,
  }: {
    ft: Translator;
    tableUid?: string;
    fields: FieldDef[];
    filter: FilterGroup;
    sorts: SortSpec[];
    groups: GroupLevelSpec[];
    totalMatched?: number | null;
    busy?: boolean;
    views?: TableViewItem[];
    activeView?: TableViewItem | null;
    canWrite?: boolean;
    isProjectAdmin?: boolean;
    onQueryParamsChanged: (params: {
      filter: FilterGroup;
      sorts: SortSpec[];
      groups: GroupLevelSpec[];
    }) => void;
    onSelectView?: (viewUid: string) => void;
    onCreateView?: (name: string, viewType: TableViewType, scope: TableViewScope) => Promise<void>;
    onSaveViewConfig?: () => Promise<void>;
    onDuplicateView?: (viewUid: string, newName: string) => Promise<void>;
    onRenameView?: (viewUid: string, newName: string) => Promise<void>;
    onSetDefaultView?: (viewUid: string, sharedDefault: boolean) => Promise<void>;
    onToggleFavoriteView?: (viewUid: string, nextFav: boolean) => Promise<void>;
    onOpenBatchUpdate?: () => void;
  } = $props();

  const OPERATORS: FilterOperator[] = [
    "eq",
    "neq",
    "contains",
    "not_contains",
    "in",
    "not_in",
    "is_empty",
    "is_not_empty",
    "gt",
    "gte",
    "lt",
    "lte",
    "relative_date",
    "is_current_user",
    "is_not_current_user",
  ];

  const NO_VALUE_OPERATORS = new Set<FilterOperator>([
    "is_empty",
    "is_not_empty",
    "is_current_user",
    "is_not_current_user",
  ]);

  const RELATIVE_DATES: RelativeDatePreset[] = [
    "today",
    "yesterday",
    "tomorrow",
    "past_7_days",
    "next_7_days",
    "past_30_days",
    "next_30_days",
    "this_week",
    "this_month",
  ];

  const VIEW_TYPES: TableViewType[] = ["grid", "kanban", "calendar", "gallery", "form"];

  function cloneFilterGroup(group: FilterGroup): FilterGroup {
    return {
      logic: group.logic,
      nodes: group.nodes.map((node): FilterNode => {
        if (node.kind === "condition") {
          return {
            kind: "condition",
            field_uid: node.field_uid,
            operator: node.operator,
            value: node.value ?? "",
            values: Array.isArray(node.values) ? [...node.values] : [],
            relative_date: node.relative_date ?? null,
          };
        }
        const child = cloneFilterGroup(node);
        return { kind: "group", logic: child.logic, nodes: child.nodes };
      }),
    };
  }

  let draftFilter = $state<FilterGroup>({ logic: "and", nodes: [] });
  let draftSorts = $state<SortSpec[]>([]);
  let draftGroups = $state<GroupLevelSpec[]>([]);
  let lastSyncedKey = $state<string>("");

  let activePanel = $state<"none" | "filter" | "sort" | "group">("none");

  // Optional T071 view creation / rename draft state
  let showCreateForm = $state(false);
  let newViewName = $state("");
  let newViewType = $state<TableViewType>("grid");
  let newViewScope = $state<TableViewScope>("personal");
  let renaming = $state(false);
  let renameDraft = $state("");

  const fieldByUid = $derived.by(() => {
    const map = new Map<string, FieldDef>();
    for (const f of fields) map.set(f.field_uid, f);
    return map;
  });

  $effect(() => {
    const incomingKey = JSON.stringify({
      tableUid,
      filter,
      sorts,
      groups,
    });
    if (incomingKey !== lastSyncedKey) {
      lastSyncedKey = incomingKey;
      draftFilter = cloneFilterGroup(filter);
      draftSorts = sorts.map((s) => ({ ...s }));
      draftGroups = groups.map((g) => ({ ...g }));
    }
  });

  function countFilterItems(group: FilterGroup): number {
    let count = 0;
    for (const node of group.nodes) {
      if (node.kind === "condition") {
        count += 1;
      } else {
        const sub = countFilterItems(node);
        count += sub > 0 ? sub : 1;
      }
    }
    return count;
  }

  const filterBadgeCount = $derived(countFilterItems(draftFilter));
  const hasAnyDraftQuery = $derived(
    draftFilter.nodes.length > 0 || draftSorts.length > 0 || draftGroups.length > 0,
  );
  const hasAnyActiveQuery = $derived(
    filter.nodes.length > 0 || sorts.length > 0 || groups.length > 0,
  );

  function firstFieldUid(): string {
    return fields[0]?.field_uid ?? "";
  }

  function getFieldOptions(field?: FieldDef): SelectOption[] {
    if (!field) return [];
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

  function pathKey(path: number[]): string {
    return path.length === 0 ? "root" : path.join("-");
  }

  function mapGroupAtPath(
    group: FilterGroup,
    path: number[],
    updater: (target: FilterGroup) => FilterGroup,
  ): FilterGroup {
    if (path.length === 0) {
      return updater(group);
    }
    const [head, ...rest] = path;
    return {
      ...group,
      nodes: group.nodes.map((node, idx) => {
        if (idx !== head || node.kind !== "group") return node;
        const nextChild = mapGroupAtPath(node, rest, updater);
        return { kind: "group", logic: nextChild.logic, nodes: nextChild.nodes };
      }),
    };
  }

  function makeEmptyCondition(): FilterNode {
    return {
      kind: "condition",
      field_uid: firstFieldUid(),
      operator: "eq",
      value: "",
      values: [],
      relative_date: null,
    };
  }

  function handleGroupLogicChange(path: number[], ev: Event): void {
    const logic = (ev.currentTarget as HTMLSelectElement).value as FilterLogic;
    draftFilter = mapGroupAtPath(draftFilter, path, (g) => ({ ...g, logic }));
  }

  function addConditionAt(path: number[]): void {
    if (!firstFieldUid()) return;
    draftFilter = mapGroupAtPath(draftFilter, path, (g) => ({
      ...g,
      nodes: [...g.nodes, makeEmptyCondition()],
    }));
  }

  function addNestedGroupAt(path: number[]): void {
    if (!firstFieldUid()) return;
    draftFilter = mapGroupAtPath(draftFilter, path, (g) => {
      const nextLogic: FilterLogic = g.logic === "and" ? "or" : "and";
      const subNode: FilterNode = {
        kind: "group",
        logic: nextLogic,
        nodes: [makeEmptyCondition()],
      };
      return {
        ...g,
        nodes: [...g.nodes, subNode],
      };
    });
  }

  function removeNodeAt(parentPath: number[], idx: number): void {
    draftFilter = mapGroupAtPath(draftFilter, parentPath, (g) => ({
      ...g,
      nodes: g.nodes.filter((_, i) => i !== idx),
    }));
  }

  function updateConditionAt(
    parentPath: number[],
    idx: number,
    patch: Partial<FilterCondition>,
  ): void {
    draftFilter = mapGroupAtPath(draftFilter, parentPath, (g) => ({
      ...g,
      nodes: g.nodes.map((node, i) => {
        if (i !== idx || node.kind !== "condition") return node;
        return { ...node, ...patch };
      }),
    }));
  }

  function handleCondFieldChange(parentPath: number[], idx: number, ev: Event): void {
    const nextFieldUid = (ev.currentTarget as HTMLSelectElement).value;
    updateConditionAt(parentPath, idx, {
      field_uid: nextFieldUid,
      value: "",
      values: [],
    });
  }

  function handleCondOperatorChange(parentPath: number[], idx: number, ev: Event): void {
    const nextOp = (ev.currentTarget as HTMLSelectElement).value as FilterOperator;
    if (nextOp === "relative_date") {
      updateConditionAt(parentPath, idx, {
        operator: nextOp,
        value: null,
        values: [],
        relative_date: "today",
      });
    } else if (NO_VALUE_OPERATORS.has(nextOp)) {
      updateConditionAt(parentPath, idx, {
        operator: nextOp,
        value: null,
        values: [],
        relative_date: null,
      });
    } else {
      updateConditionAt(parentPath, idx, {
        operator: nextOp,
        relative_date: null,
      });
    }
  }

  function handleCondRelDateChange(parentPath: number[], idx: number, ev: Event): void {
    const rd = (ev.currentTarget as HTMLSelectElement).value as RelativeDatePreset;
    updateConditionAt(parentPath, idx, { relative_date: rd });
  }

  function handleCondSelectValueChange(parentPath: number[], idx: number, ev: Event): void {
    const raw = (ev.currentTarget as HTMLSelectElement).value;
    updateConditionAt(parentPath, idx, { value: raw });
  }

  function handleCondBoolValueChange(parentPath: number[], idx: number, ev: Event): void {
    const raw = (ev.currentTarget as HTMLSelectElement).value;
    if (raw === "true") {
      updateConditionAt(parentPath, idx, { value: true });
    } else if (raw === "false") {
      updateConditionAt(parentPath, idx, { value: false });
    } else {
      updateConditionAt(parentPath, idx, { value: "" });
    }
  }

  function handleCondTextValueInput(
    parentPath: number[],
    idx: number,
    operator: FilterOperator,
    ev: Event,
  ): void {
    const raw = (ev.currentTarget as HTMLInputElement).value;
    if (operator === "in" || operator === "not_in") {
      updateConditionAt(parentPath, idx, {
        values: raw
          .split(/[,，]/)
          .map((s) => s.trim())
          .filter(Boolean),
      });
    } else {
      updateConditionAt(parentPath, idx, { value: raw });
    }
  }

  function resolveSelectValue(field: FieldDef | undefined, raw: unknown): unknown {
    if (!field || typeof raw !== "string") return raw;
    if (
      field.field_type !== "single_select" &&
      field.field_type !== "status" &&
      field.field_type !== "multi_select"
    ) {
      return raw;
    }
    const opts = getFieldOptions(field);
    if (opts.length === 0) return raw;
    const byId = opts.find((o) => o.id === raw);
    if (byId) return byId.id;
    const byLabel = opts.find((o) => o.label.toLowerCase() === raw.trim().toLowerCase());
    return byLabel ? byLabel.id : raw;
  }

  function normalizeGroupForSubmit(group: FilterGroup): FilterGroup {
    const nodes: FilterNode[] = [];
    for (const node of group.nodes) {
      if (node.kind === "condition") {
        if (!node.field_uid) continue;
        const field = fieldByUid.get(node.field_uid);
        if (node.operator === "relative_date") {
          nodes.push({
            kind: "condition",
            field_uid: node.field_uid,
            operator: node.operator,
            value: null,
            values: [],
            relative_date: node.relative_date ?? "today",
          });
        } else if (NO_VALUE_OPERATORS.has(node.operator)) {
          nodes.push({
            kind: "condition",
            field_uid: node.field_uid,
            operator: node.operator,
            value: null,
            values: [],
            relative_date: null,
          });
        } else if (node.operator === "in" || node.operator === "not_in") {
          nodes.push({
            kind: "condition",
            field_uid: node.field_uid,
            operator: node.operator,
            value: null,
            values: (node.values ?? []).map((v) => resolveSelectValue(field, v)),
            relative_date: null,
          });
        } else {
          nodes.push({
            kind: "condition",
            field_uid: node.field_uid,
            operator: node.operator,
            value: resolveSelectValue(field, node.value ?? ""),
            values: [],
            relative_date: null,
          });
        }
      } else {
        const sub = normalizeGroupForSubmit(node);
        if (sub.nodes.length > 0) {
          nodes.push({ kind: "group", logic: sub.logic, nodes: sub.nodes });
        }
      }
    }
    return { logic: group.logic, nodes };
  }

  function addSort(): void {
    const fuid = firstFieldUid();
    if (!fuid) return;
    draftSorts = [...draftSorts, { field_uid: fuid, direction: "asc", nulls_last: true }];
  }

  function removeSort(index: number): void {
    draftSorts = draftSorts.filter((_, i) => i !== index);
  }

  function handleSortFieldChange(index: number, ev: Event): void {
    const fieldUid = (ev.currentTarget as HTMLSelectElement).value;
    draftSorts = draftSorts.map((s, i) => (i === index ? { ...s, field_uid: fieldUid } : s));
  }

  function handleSortDirChange(index: number, ev: Event): void {
    const direction = (ev.currentTarget as HTMLSelectElement).value as "asc" | "desc";
    draftSorts = draftSorts.map((s, i) => (i === index ? { ...s, direction } : s));
  }

  function addGroupLevel(): void {
    const fuid = firstFieldUid();
    if (!fuid || draftGroups.length >= 4) return;
    const unused = fields.find((f) => !draftGroups.some((g) => g.field_uid === f.field_uid));
    draftGroups = [
      ...draftGroups,
      { field_uid: unused?.field_uid ?? fuid, direction: "asc" },
    ];
  }

  function removeGroupLevel(index: number): void {
    draftGroups = draftGroups.filter((_, i) => i !== index);
  }

  function handleGroupFieldChange(index: number, ev: Event): void {
    const fieldUid = (ev.currentTarget as HTMLSelectElement).value;
    draftGroups = draftGroups.map((g, i) => (i === index ? { ...g, field_uid: fieldUid } : g));
  }

  function handleGroupDirChange(index: number, ev: Event): void {
    const direction = (ev.currentTarget as HTMLSelectElement).value as "asc" | "desc";
    draftGroups = draftGroups.map((g, i) => (i === index ? { ...g, direction } : g));
  }

  function handleApplyQuery(): void {
    const normalizedFilter = normalizeGroupForSubmit(draftFilter);
    const nextSorts = draftSorts.filter((s) => Boolean(s.field_uid)).map((s) => ({ ...s }));
    const nextGroups = draftGroups.filter((g) => Boolean(g.field_uid)).map((g) => ({ ...g }));
    draftFilter = cloneFilterGroup(normalizedFilter);
    draftSorts = nextSorts.map((s) => ({ ...s }));
    draftGroups = nextGroups.map((g) => ({ ...g }));
    onQueryParamsChanged({
      filter: normalizedFilter,
      sorts: nextSorts,
      groups: nextGroups,
    });
  }

  function handleResetAll(): void {
    const emptyFilter: FilterGroup = { logic: "and", nodes: [] };
    draftFilter = cloneFilterGroup(emptyFilter);
    draftSorts = [];
    draftGroups = [];
    onQueryParamsChanged({
      filter: emptyFilter,
      sorts: [],
      groups: [],
    });
  }

  function togglePanel(panel: "filter" | "sort" | "group"): void {
    activePanel = activePanel === panel ? "none" : panel;
  }

  async function handleCreateViewSubmit(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!onCreateView || !newViewName.trim()) return;
    await onCreateView(newViewName.trim(), newViewType, newViewScope);
    newViewName = "";
    showCreateForm = false;
  }

  async function handleRenameViewSubmit(): Promise<void> {
    if (!onRenameView || !activeView || !renameDraft.trim()) return;
    await onRenameView(activeView.view_uid, renameDraft.trim());
    renaming = false;
  }

  function startRenameView(): void {
    if (!activeView) return;
    renameDraft = activeView.name;
    renaming = !renaming;
  }

  function triggerDuplicateView(): void {
    if (!onDuplicateView || !activeView) return;
    void onDuplicateView(activeView.view_uid, `${activeView.name}${ft("tables.duplicate_suffix")}`);
  }
</script>

{#snippet renderFilterGroup(group: FilterGroup, path: number[], depth: number)}
  {@const key = pathKey(path)}
  <div
    class={depth > 0 ? "nk-nested-group" : "nk-root-group"}
    data-testid={`filter-group-${key}`}
  >
    <div class="nk-inline-row">
      {#if depth > 0}
        <span class="nk-tag">{ft("tables.query.nested_group_label")}</span>
      {/if}
      <label for={`filter-logic-${key}`}>{ft("tables.query.logic_label")}</label>
      <select
        id={`filter-logic-${key}`}
        class="nk-input nk-compact-select"
        value={group.logic}
        data-testid={`filter-logic-${key}`}
        onchange={(e) => handleGroupLogicChange(path, e)}
      >
        <option value="and">{ft("tables.query.logic.and")}</option>
        <option value="or">{ft("tables.query.logic.or")}</option>
      </select>
      <button
        type="button"
        class="nk-button"
        disabled={busy || fields.length === 0}
        data-testid={`filter-add-cond-${key}`}
        onclick={() => addConditionAt(path)}
      >
        {ft("tables.query.add_condition")}
      </button>
      {#if depth < 2}
        <button
          type="button"
          class="nk-button"
          disabled={busy || fields.length === 0}
          data-testid={`filter-add-group-${key}`}
          onclick={() => addNestedGroupAt(path)}
        >
          {ft("tables.query.add_group")}
        </button>
      {/if}
      {#if depth > 0}
        <button
          type="button"
          class="nk-button"
          disabled={busy}
          data-testid={`filter-remove-${key}`}
          onclick={() => removeNodeAt(path.slice(0, -1), path[path.length - 1] ?? 0)}
        >
          {ft("tables.query.remove_btn")}
        </button>
      {/if}
    </div>

    {#if group.nodes.length === 0}
      <p class="nk-muted nk-hint-text">{ft("tables.query.no_conditions_hint")}</p>
    {:else}
      <div class="nk-group-nodes">
        {#each group.nodes as node, idx (idx)}
          {@const nodePath = [...path, idx]}
          {@const nodeKey = pathKey(nodePath)}
          {#if node.kind === "condition"}
            {@const condField = fieldByUid.get(node.field_uid)}
            {@const selectOpts = getFieldOptions(condField)}
            {@const isSelectEq =
              Boolean(condField) &&
              (condField!.field_type === "single_select" || condField!.field_type === "status") &&
              (node.operator === "eq" || node.operator === "neq") &&
              selectOpts.length > 0}
            {@const isBoolEq =
              Boolean(condField) &&
              condField!.field_type === "checkbox" &&
              (node.operator === "eq" || node.operator === "neq")}
            <div class="nk-condition-row" data-testid={`filter-cond-${nodeKey}`}>
              <select
                class="nk-input nk-compact-select"
                value={node.field_uid}
                aria-label={ft("tables.query.field_label")}
                data-testid={`filter-cond-field-${nodeKey}`}
                onchange={(e) => handleCondFieldChange(path, idx, e)}
              >
                {#each fields as f (f.field_uid)}
                  <option value={f.field_uid}>{f.name}</option>
                {/each}
              </select>

              <select
                class="nk-input nk-compact-select"
                value={node.operator}
                aria-label={ft("tables.query.operator_label")}
                data-testid={`filter-cond-op-${nodeKey}`}
                onchange={(e) => handleCondOperatorChange(path, idx, e)}
              >
                {#each OPERATORS as op (op)}
                  <option value={op}>{ft(`tables.query.op.${op}`)}</option>
                {/each}
              </select>

              {#if node.operator === "relative_date"}
                <select
                  class="nk-input nk-compact-select"
                  value={node.relative_date ?? "today"}
                  aria-label={ft("tables.query.relative_date_label")}
                  data-testid={`filter-cond-reldate-${nodeKey}`}
                  onchange={(e) => handleCondRelDateChange(path, idx, e)}
                >
                  {#each RELATIVE_DATES as rd (rd)}
                    <option value={rd}>{ft(`tables.query.rel_date.${rd}`)}</option>
                  {/each}
                </select>
              {:else if !NO_VALUE_OPERATORS.has(node.operator)}
                {#if isSelectEq}
                  <select
                    class="nk-input nk-compact-select"
                    value={String(node.value ?? "")}
                    aria-label={ft("tables.query.value_label")}
                    data-testid={`filter-cond-value-${nodeKey}`}
                    onchange={(e) => handleCondSelectValueChange(path, idx, e)}
                  >
                    <option value="">{ft("tables.select.none")}</option>
                    {#each selectOpts as opt (opt.id)}
                      <option value={opt.id}>{opt.label}</option>
                    {/each}
                  </select>
                {:else if isBoolEq}
                  <select
                    class="nk-input nk-compact-select"
                    value={node.value === true ? "true" : node.value === false ? "false" : ""}
                    aria-label={ft("tables.query.value_label")}
                    data-testid={`filter-cond-value-${nodeKey}`}
                    onchange={(e) => handleCondBoolValueChange(path, idx, e)}
                  >
                    <option value="">{ft("tables.select.none")}</option>
                    <option value="true">{ft("tables.bool.yes")}</option>
                    <option value="false">{ft("tables.bool.no")}</option>
                  </select>
                {:else}
                  <input
                    class="nk-input nk-value-input"
                    type="text"
                    aria-label={ft("tables.query.value_label")}
                    value={node.operator === "in" || node.operator === "not_in" ? (node.values ?? []).map(String).join(",") : String(node.value ?? "")}
                    placeholder={ft("tables.query.value_placeholder")}
                    data-testid={`filter-cond-value-${nodeKey}`}
                    oninput={(e) => handleCondTextValueInput(path, idx, node.operator, e)}
                  />
                {/if}
              {/if}

              <button
                type="button"
                class="nk-button"
                disabled={busy}
                data-testid={`filter-remove-${nodeKey}`}
                onclick={() => removeNodeAt(path, idx)}
              >
                {ft("tables.query.remove_btn")}
              </button>
            </div>
          {:else}
            {@render renderFilterGroup(node, nodePath, depth + 1)}
          {/if}
        {/each}
      </div>
    {/if}
  </div>
{/snippet}

<section
  class="nk-views-bar"
  aria-label={ft("tables.views.toolbar_label")}
  data-testid="filter-sort-group-bar"
>
  {#if views.length > 0 || onCreateView}
    <div class="nk-views-tabs" role="tablist" aria-label={ft("tables.views.toolbar_label")}>
      {#each views as view (view.view_uid)}
        <button
          type="button"
          role="tab"
          aria-selected={activeView?.view_uid === view.view_uid}
          class="nk-view-tab"
          class:active={activeView?.view_uid === view.view_uid}
          onclick={() => onSelectView?.(view.view_uid)}
          data-testid={`view-tab-${view.view_uid}`}
        >
          <span>{view.name}</span>
          <span class="nk-tag">{ft(`tables.views.type.${view.view_type}`)}</span>
          <span class="nk-tag">{ft(`tables.views.scope.${view.scope}`)}</span>
          {#if view.is_favorite}
            <span aria-label={ft("tables.views.favorited_badge")}>★</span>
          {/if}
          {#if view.is_default}
            <span class="nk-tag">{ft("tables.views.default_badge")}</span>
          {/if}
        </button>
      {/each}
      {#if onCreateView}
        <button
          type="button"
          class="nk-button"
          onclick={() => (showCreateForm = !showCreateForm)}
          data-testid="view-create-toggle"
        >
          {ft("tables.views.new_btn")}
        </button>
      {/if}
    </div>

    {#if showCreateForm && onCreateView}
      <form class="nk-view-create-row" onsubmit={handleCreateViewSubmit}>
        <input
          class="nk-input nk-value-input"
          type="text"
          bind:value={newViewName}
          aria-label={ft("tables.views.name_placeholder")}
          placeholder={ft("tables.views.name_placeholder")}
          data-testid="view-create-name"
        />
        <select
          class="nk-input nk-compact-select"
          bind:value={newViewType}
          aria-label={ft("tables.views.type_label")}
        >
          {#each VIEW_TYPES as vt (vt)}
            <option value={vt}>{ft(`tables.views.type.${vt}`)}</option>
          {/each}
        </select>
        <select
          class="nk-input nk-compact-select"
          bind:value={newViewScope}
          aria-label={ft("tables.views.scope_label")}
        >
          <option value="personal">{ft("tables.views.scope.personal")}</option>
          {#if isProjectAdmin}
            <option value="shared">{ft("tables.views.scope.shared")}</option>
          {/if}
        </select>
        <button type="submit" class="nk-button nk-button-primary" data-testid="view-create-submit">
          {ft("tables.views.create_submit")}
        </button>
      </form>
    {/if}
  {/if}

  <div class="nk-query-actions">
    <button
      type="button"
      class={`nk-button ${activePanel === "filter" || filterBadgeCount > 0 ? "nk-button-active" : ""}`}
      aria-expanded={activePanel === "filter"}
      onclick={() => togglePanel("filter")}
      data-testid="toggle-filter-panel"
    >
      {ft("tables.query.filter_btn", { count: filterBadgeCount })}
    </button>
    <button
      type="button"
      class={`nk-button ${activePanel === "sort" || draftSorts.length > 0 ? "nk-button-active" : ""}`}
      aria-expanded={activePanel === "sort"}
      onclick={() => togglePanel("sort")}
      data-testid="toggle-sort-panel"
    >
      {ft("tables.query.sort_btn", { count: draftSorts.length })}
    </button>
    <button
      type="button"
      class={`nk-button ${activePanel === "group" || draftGroups.length > 0 ? "nk-button-active" : ""}`}
      aria-expanded={activePanel === "group"}
      onclick={() => togglePanel("group")}
      data-testid="toggle-group-panel"
    >
      {ft("tables.query.group_btn", { count: draftGroups.length })}
    </button>

    <button
      type="button"
      class="nk-button nk-button-primary"
      disabled={busy}
      onclick={handleApplyQuery}
      data-testid="query-apply-btn"
    >
      {ft("tables.query.apply_btn")}
    </button>

    <button
      type="button"
      class="nk-button"
      disabled={busy || (!hasAnyDraftQuery && !hasAnyActiveQuery)}
      onclick={handleResetAll}
      data-testid="query-reset-btn"
    >
      {ft("tables.query.reset_btn")}
    </button>

    {#if totalMatched !== null && hasAnyActiveQuery}
      <span class="nk-muted" data-testid="query-matched-count">
        {ft("tables.query.matched_count", { count: totalMatched })}
      </span>
    {/if}

    {#if canWrite && onOpenBatchUpdate}
      <button
        type="button"
        class="nk-button"
        onclick={onOpenBatchUpdate}
        data-testid="open-batch-update-btn"
      >
        {ft("tables.batch.open_btn")}
      </button>
    {/if}

    {#if activeView}
      {#if onToggleFavoriteView}
        <button
          type="button"
          class="nk-button"
          onclick={() => void onToggleFavoriteView(activeView.view_uid, !activeView.is_favorite)}
          data-testid="view-favorite-btn"
        >
          {activeView.is_favorite ? ft("tables.views.unfavorite_btn") : ft("tables.views.favorite_btn")}
        </button>
      {/if}
      {#if onSetDefaultView}
        <button
          type="button"
          class="nk-button"
          onclick={() => void onSetDefaultView(activeView.view_uid, false)}
          data-testid="view-default-btn"
        >
          {ft("tables.views.set_default_btn")}
        </button>
      {/if}
      {#if onDuplicateView}
        <button
          type="button"
          class="nk-button"
          onclick={triggerDuplicateView}
          data-testid="view-duplicate-btn"
        >
          {ft("tables.views.duplicate_btn")}
        </button>
      {/if}
      {#if activeView.can_edit}
        {#if onRenameView}
          <button
            type="button"
            class="nk-button"
            onclick={startRenameView}
            data-testid="view-rename-toggle"
          >
            {ft("tables.views.rename_btn")}
          </button>
        {/if}
        {#if onSaveViewConfig}
          <button
            type="button"
            class="nk-button nk-button-primary"
            onclick={() => void onSaveViewConfig()}
            data-testid="view-save-btn"
          >
            {ft("tables.views.save_btn")}
          </button>
        {/if}
      {/if}
    {/if}
  </div>

  {#if renaming && activeView && onRenameView}
    <div class="nk-view-create-row">
      <input
        class="nk-input nk-value-input"
        type="text"
        bind:value={renameDraft}
        aria-label={ft("tables.views.rename_input_label")}
        data-testid="view-rename-input"
      />
      <button
        type="button"
        class="nk-button nk-button-primary"
        onclick={() => void handleRenameViewSubmit()}
        data-testid="view-rename-save"
      >
        {ft("tables.field_save_btn")}
      </button>
    </div>
  {/if}

  {#if activePanel === "filter"}
    <div class="nk-builder-panel" data-testid="filter-builder-panel">
      {@render renderFilterGroup(draftFilter, [], 0)}
    </div>
  {/if}

  {#if activePanel === "sort"}
    <div class="nk-builder-panel" data-testid="sort-builder-panel">
      {#if draftSorts.length === 0}
        <p class="nk-muted nk-hint-text">{ft("tables.query.no_sorts_hint")}</p>
      {:else}
        {#each draftSorts as s, idx (idx)}
          <div class="nk-condition-row" data-testid={`sort-rule-${idx}`}>
            <select
              class="nk-input nk-compact-select"
              value={s.field_uid}
              aria-label={ft("tables.query.field_label")}
              data-testid={`sort-field-${idx}`}
              onchange={(e) => handleSortFieldChange(idx, e)}
            >
              {#each fields as f (f.field_uid)}
                <option value={f.field_uid}>{f.name}</option>
              {/each}
            </select>
            <select
              class="nk-input nk-compact-select"
              value={s.direction}
              aria-label={ft("tables.query.sort_direction_label")}
              data-testid={`sort-dir-${idx}`}
              onchange={(e) => handleSortDirChange(idx, e)}
            >
              <option value="asc">{ft("tables.query.sort.asc")}</option>
              <option value="desc">{ft("tables.query.sort.desc")}</option>
            </select>
            <button
              type="button"
              class="nk-button"
              disabled={busy}
              data-testid={`sort-remove-${idx}`}
              onclick={() => removeSort(idx)}
            >
              {ft("tables.query.remove_btn")}
            </button>
          </div>
        {/each}
      {/if}
      <div class="nk-inline-row">
        <button
          type="button"
          class="nk-button"
          disabled={busy || fields.length === 0}
          data-testid="add-sort-btn"
          onclick={addSort}
        >
          {ft("tables.query.add_sort")}
        </button>
      </div>
    </div>
  {/if}

  {#if activePanel === "group"}
    <div class="nk-builder-panel" data-testid="group-builder-panel">
      {#if draftGroups.length === 0}
        <p class="nk-muted nk-hint-text">{ft("tables.query.no_groups_hint")}</p>
      {:else}
        {#each draftGroups as g, idx (idx)}
          <div class="nk-condition-row" data-testid={`group-level-${idx}`}>
            <span class="nk-tag">{ft("tables.query.group_level_badge", { level: idx + 1 })}</span>
            <select
              class="nk-input nk-compact-select"
              value={g.field_uid}
              aria-label={ft("tables.query.field_label")}
              data-testid={`group-field-${idx}`}
              onchange={(e) => handleGroupFieldChange(idx, e)}
            >
              {#each fields as f (f.field_uid)}
                <option value={f.field_uid}>{f.name}</option>
              {/each}
            </select>
            <select
              class="nk-input nk-compact-select"
              value={g.direction}
              aria-label={ft("tables.query.sort_direction_label")}
              data-testid={`group-dir-${idx}`}
              onchange={(e) => handleGroupDirChange(idx, e)}
            >
              <option value="asc">{ft("tables.query.sort.asc")}</option>
              <option value="desc">{ft("tables.query.sort.desc")}</option>
            </select>
            <button
              type="button"
              class="nk-button"
              disabled={busy}
              data-testid={`group-remove-${idx}`}
              onclick={() => removeGroupLevel(idx)}
            >
              {ft("tables.query.remove_btn")}
            </button>
          </div>
        {/each}
      {/if}
      <div class="nk-inline-row">
        <button
          type="button"
          class="nk-button"
          disabled={busy || fields.length === 0 || draftGroups.length >= 4}
          data-testid="add-group-level-btn"
          onclick={addGroupLevel}
        >
          {ft("tables.query.add_group_level")}
        </button>
      </div>
    </div>
  {/if}
</section>

<style>
  .nk-views-bar {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    padding: 0.6rem 0.75rem;
    background: var(--nk-surface, #ffffff);
    border: 1px solid var(--nk-border, #d9dce3);
    border-radius: 6px;
    margin-bottom: 0.75rem;
  }
  .nk-views-tabs,
  .nk-query-actions,
  .nk-view-create-row,
  .nk-condition-row,
  .nk-inline-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
  }
  .nk-view-tab {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    padding: 0.3rem 0.6rem;
    border: 1px solid var(--nk-border, #d9dce3);
    border-radius: 6px;
    background: var(--nk-surface-subtle, #f6f8fa);
    color: inherit;
    cursor: pointer;
  }
  .nk-view-tab.active {
    border-color: var(--nk-accent, #1d4ed8);
    background: var(--nk-surface, #ffffff);
    font-weight: 600;
  }
  .nk-button-active {
    border-color: var(--nk-accent, #1d4ed8);
    font-weight: 600;
  }
  .nk-tag {
    font-size: 0.8rem;
    color: var(--nk-text-muted, #4b5563);
  }
  .nk-builder-panel {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    padding: 0.6rem;
    background: var(--nk-surface-subtle, #f6f8fa);
    border: 1px solid var(--nk-border, #d9dce3);
    border-radius: 6px;
  }
  .nk-root-group,
  .nk-group-nodes {
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
  }
  .nk-nested-group {
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
    padding: 0.5rem 0.65rem;
    margin-left: 0.75rem;
    border-left: 3px solid var(--nk-accent, #1d4ed8);
    border-top: 1px solid var(--nk-border, #d9dce3);
    border-right: 1px solid var(--nk-border, #d9dce3);
    border-bottom: 1px solid var(--nk-border, #d9dce3);
    border-radius: 4px;
    background: var(--nk-surface, #ffffff);
  }
  .nk-compact-select {
    width: auto;
    max-width: 14rem;
  }
  .nk-value-input {
    width: auto;
    min-width: 11rem;
    max-width: 18rem;
  }
  .nk-hint-text {
    margin: 0;
    font-size: 0.85rem;
  }
</style>

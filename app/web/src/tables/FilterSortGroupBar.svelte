<!--
  T069: Compact Tower-style Filter / Sort / Group Controls using anchored Popovers.
  Sits flat inside the slim View & Query subtoolbar with zero vertical chrome bloat.
  Zero hardcoded UI strings: every label resolves through `ft(...)`.
-->
<script lang="ts">
  import Icon from "../ui/Icon.svelte";
  import Popover from "../ui/Popover.svelte";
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
    hideGroupTrigger = false,
    onQueryParamsChanged,
  }: {
    ft: Translator;
    tableUid?: string;
    fields: FieldDef[];
    filter: FilterGroup;
    sorts: SortSpec[];
    groups: GroupLevelSpec[];
    totalMatched?: number | null;
    busy?: boolean;
    hideGroupTrigger?: boolean;
    onQueryParamsChanged: (params: {
      filter: FilterGroup;
      sorts: SortSpec[];
      groups: GroupLevelSpec[];
    }) => void;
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

  let filterOpen = $state(false);
  let sortOpen = $state(false);
  let groupOpen = $state(false);

  export function openGroupPopover(): void {
    filterOpen = false;
    sortOpen = false;
    groupOpen = true;
  }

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

  function handleApplyQuery(close?: () => void): void {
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
    close?.();
  }

  function handleResetAll(close?: () => void): void {
    const emptyFilter: FilterGroup = { logic: "and", nodes: [] };
    draftFilter = cloneFilterGroup(emptyFilter);
    draftSorts = [];
    draftGroups = [];
    onQueryParamsChanged({
      filter: emptyFilter,
      sorts: [],
      groups: [],
    });
    close?.();
  }
</script>

{#snippet renderFilterGroup(group: FilterGroup, path: number[], depth: number)}
  {@const key = pathKey(path)}
  <div
    class={depth > 0 ? "nk-q-nested" : "nk-q-root"}
    data-testid={`filter-group-${key}`}
  >
    <div class="nk-q-row">
      {#if depth > 0}
        <span class="nk-badge nk-badge--muted">{ft("tables.query.nested_group_label")}</span>
      {/if}
      <label class="nk-q-label" for={`filter-logic-${key}`}>{ft("tables.query.logic_label")}</label>
      <select
        id={`filter-logic-${key}`}
        class="nk-input nk-q-select"
        value={group.logic}
        data-testid={`filter-logic-${key}`}
        onchange={(e) => handleGroupLogicChange(path, e)}
      >
        <option value="and">{ft("tables.query.logic.and")}</option>
        <option value="or">{ft("tables.query.logic.or")}</option>
      </select>
      <button
        type="button"
        class="nk-btn-ghost nk-q-sm-btn"
        disabled={busy || fields.length === 0}
        data-testid={`filter-add-cond-${key}`}
        onclick={() => addConditionAt(path)}
      >
        <Icon name="plus" size={13} />
        <span>{ft("tables.query.add_condition")}</span>
      </button>
      {#if depth < 2}
        <button
          type="button"
          class="nk-btn-ghost nk-q-sm-btn"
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
          class="nk-icon-btn nk-icon-btn--sm"
          disabled={busy}
          aria-label={ft("tables.query.remove_btn")}
          data-testid={`filter-remove-${key}`}
          onclick={() => removeNodeAt(path.slice(0, -1), path[path.length - 1] ?? 0)}
        >
          <Icon name="close" size={13} />
        </button>
      {/if}
    </div>

    {#if group.nodes.length === 0}
      <p class="nk-q-hint">{ft("tables.query.no_conditions_hint")}</p>
    {:else}
      <div class="nk-q-nodes">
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
            <div class="nk-q-cond-row" data-testid={`filter-cond-${nodeKey}`}>
              <select
                class="nk-input nk-q-select"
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
                class="nk-input nk-q-select"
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
                  class="nk-input nk-q-select"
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
                    class="nk-input nk-q-select"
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
                    class="nk-input nk-q-select"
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
                    class="nk-input nk-q-val-input"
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
                class="nk-icon-btn nk-icon-btn--sm"
                disabled={busy}
                aria-label={ft("tables.query.remove_btn")}
                data-testid={`filter-remove-${nodeKey}`}
                onclick={() => removeNodeAt(path, idx)}
              >
                <Icon name="close" size={13} />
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

<div class="nk-q-bar" data-testid="filter-sort-group-bar">
  <!-- Filter Popover -->
  <Popover
    bind:open={filterOpen}
    align="right"
    width="34rem"
    label={ft("tables.query.filter_btn", { count: filterBadgeCount })}
    testid="filter-builder-panel"
  >
    {#snippet trigger({ toggle, open })}
      <button
        type="button"
        class="nk-btn-ghost nk-q-trigger"
        class:is-active={open || filterBadgeCount > 0}
        aria-expanded={open}
        data-testid="toggle-filter-panel"
        onclick={() => {
          sortOpen = false;
          groupOpen = false;
          toggle();
        }}
      >
        <Icon name="filter" size={14} />
        <span>{ft("tables.query.filter_btn", { count: filterBadgeCount })}</span>
      </button>
    {/snippet}
    {#snippet children({ close })}
      <div class="nk-q-pop-body">
        {@render renderFilterGroup(draftFilter, [], 0)}
        <div class="nk-q-pop-foot">
          <button
            type="button"
            class="nk-btn-ghost"
            disabled={busy || (!hasAnyDraftQuery && !hasAnyActiveQuery)}
            data-testid="query-reset-btn"
            onclick={() => handleResetAll(close)}
          >
            {ft("tables.query.reset_btn")}
          </button>
          <button
            type="button"
            class="nk-button nk-button-primary"
            disabled={busy}
            data-testid="query-apply-btn"
            onclick={() => handleApplyQuery(close)}
          >
            {ft("tables.query.apply_btn")}
          </button>
        </div>
      </div>
    {/snippet}
  </Popover>

  <!-- Sort Popover -->
  <Popover
    bind:open={sortOpen}
    align="right"
    width="24rem"
    label={ft("tables.query.sort_btn", { count: draftSorts.length })}
    testid="sort-builder-panel"
  >
    {#snippet trigger({ toggle, open })}
      <button
        type="button"
        class="nk-btn-ghost nk-q-trigger"
        class:is-active={open || draftSorts.length > 0}
        aria-expanded={open}
        data-testid="toggle-sort-panel"
        onclick={() => {
          filterOpen = false;
          groupOpen = false;
          toggle();
        }}
      >
        <Icon name="sort-asc" size={14} />
        <span>{ft("tables.query.sort_btn", { count: draftSorts.length })}</span>
      </button>
    {/snippet}
    {#snippet children({ close })}
      <div class="nk-q-pop-body">
        {#if draftSorts.length === 0}
          <p class="nk-q-hint">{ft("tables.query.no_sorts_hint")}</p>
        {:else}
          <div class="nk-q-nodes">
            {#each draftSorts as s, idx (idx)}
              <div class="nk-q-cond-row" data-testid={`sort-rule-${idx}`}>
                <select
                  class="nk-input nk-q-select"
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
                  class="nk-input nk-q-select"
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
                  class="nk-icon-btn nk-icon-btn--sm"
                  disabled={busy}
                  aria-label={ft("tables.query.remove_btn")}
                  data-testid={`sort-remove-${idx}`}
                  onclick={() => removeSort(idx)}
                >
                  <Icon name="close" size={13} />
                </button>
              </div>
            {/each}
          </div>
        {/if}
        <div class="nk-q-pop-foot nk-q-pop-foot--split">
          <button
            type="button"
            class="nk-btn-ghost nk-q-sm-btn"
            disabled={busy || fields.length === 0}
            data-testid="add-sort-btn"
            onclick={addSort}
          >
            <Icon name="plus" size={13} />
            <span>{ft("tables.query.add_sort")}</span>
          </button>
          <div class="nk-q-row">
            <button
              type="button"
              class="nk-btn-ghost"
              disabled={busy || (!hasAnyDraftQuery && !hasAnyActiveQuery)}
              data-testid="query-reset-btn"
              onclick={() => handleResetAll(close)}
            >
              {ft("tables.query.reset_btn")}
            </button>
            <button
              type="button"
              class="nk-button nk-button-primary"
              disabled={busy}
              data-testid="query-apply-btn"
              onclick={() => handleApplyQuery(close)}
            >
              {ft("tables.query.apply_btn")}
            </button>
          </div>
        </div>
      </div>
    {/snippet}
  </Popover>

  <!-- Group Popover (shown inline only when active or when not folded into Tools menu) -->
  {#if !hideGroupTrigger || draftGroups.length > 0 || groupOpen}
    <Popover
      bind:open={groupOpen}
      align="right"
      width="26rem"
      label={ft("tables.query.group_btn", { count: draftGroups.length })}
      testid="group-builder-panel"
    >
      {#snippet trigger({ toggle, open })}
        <button
          type="button"
          class="nk-btn-ghost nk-q-trigger"
          class:is-active={open || draftGroups.length > 0}
          aria-expanded={open}
          data-testid="toggle-group-panel"
          onclick={() => {
            filterOpen = false;
            sortOpen = false;
            toggle();
          }}
        >
          <Icon name="group" size={14} />
          <span>{ft("tables.query.group_btn", { count: draftGroups.length })}</span>
        </button>
      {/snippet}
      {#snippet children({ close })}
        <div class="nk-q-pop-body">
          {#if draftGroups.length === 0}
            <p class="nk-q-hint">{ft("tables.query.no_groups_hint")}</p>
          {:else}
            <div class="nk-q-nodes">
              {#each draftGroups as g, idx (idx)}
                <div class="nk-q-cond-row" data-testid={`group-level-${idx}`}>
                  <span class="nk-badge nk-badge--muted">{ft("tables.query.group_level_badge", { level: idx + 1 })}</span>
                  <select
                    class="nk-input nk-q-select"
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
                    class="nk-input nk-q-select"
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
                    class="nk-icon-btn nk-icon-btn--sm"
                    disabled={busy}
                    aria-label={ft("tables.query.remove_btn")}
                    data-testid={`group-remove-${idx}`}
                    onclick={() => removeGroupLevel(idx)}
                  >
                    <Icon name="close" size={13} />
                  </button>
                </div>
              {/each}
            </div>
          {/if}
          <div class="nk-q-pop-foot nk-q-pop-foot--split">
            <button
              type="button"
              class="nk-btn-ghost nk-q-sm-btn"
              disabled={busy || fields.length === 0 || draftGroups.length >= 4}
              data-testid="add-group-level-btn"
              onclick={addGroupLevel}
            >
              <Icon name="plus" size={13} />
              <span>{ft("tables.query.add_group_level")}</span>
            </button>
            <div class="nk-q-row">
              <button
                type="button"
                class="nk-btn-ghost"
                disabled={busy || (!hasAnyDraftQuery && !hasAnyActiveQuery)}
                data-testid="query-reset-btn"
                onclick={() => handleResetAll(close)}
              >
                {ft("tables.query.reset_btn")}
              </button>
              <button
                type="button"
                class="nk-button nk-button-primary"
                disabled={busy}
                data-testid="query-apply-btn"
                onclick={() => handleApplyQuery(close)}
              >
                {ft("tables.query.apply_btn")}
              </button>
            </div>
          </div>
        </div>
      {/snippet}
    </Popover>
  {/if}

  {#if hasAnyActiveQuery}
    {#if totalMatched !== null}
      <span class="nk-badge nk-badge--accent" data-testid="query-matched-count">
        {ft("tables.query.matched_count", { count: totalMatched })}
      </span>
    {/if}
    <button
      type="button"
      class="nk-icon-btn nk-icon-btn--sm"
      disabled={busy}
      aria-label={ft("tables.query.reset_btn")}
      title={ft("tables.query.reset_btn")}
      data-testid="query-quick-reset-btn"
      onclick={() => handleResetAll()}
    >
      <Icon name="close" size={13} />
    </button>
  {/if}
</div>

<style>
  .nk-q-bar {
    display: inline-flex;
    align-items: center;
    gap: 0.2rem;
    flex-wrap: wrap;
  }

  .nk-q-trigger {
    padding: 0.28rem 0.55rem;
    font-size: 0.82rem;
    gap: 0.3rem;
  }

  .nk-q-pop-body {
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .nk-q-root,
  .nk-q-nodes {
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
  }

  .nk-q-nested {
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
    padding: 0.55rem 0.65rem;
    margin-left: 0.5rem;
    border-left: 2px solid var(--nk-accent);
    background: var(--nk-surface-subtle);
    border-radius: 8px;
  }

  .nk-q-row,
  .nk-q-cond-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.35rem;
  }

  .nk-q-label {
    font-size: 0.8rem;
    color: var(--nk-text-muted);
  }

  .nk-q-select {
    width: auto;
    max-width: 11.5rem;
    padding: 0.28rem 0.45rem;
    font-size: 0.82rem;
  }

  .nk-q-val-input {
    flex: 1 1 7.5rem;
    min-width: 6.5rem;
    padding: 0.28rem 0.5rem;
    font-size: 0.82rem;
  }

  .nk-q-sm-btn {
    padding: 0.24rem 0.5rem;
    font-size: 0.8rem;
    gap: 0.2rem;
  }

  .nk-q-hint {
    margin: 0;
    font-size: 0.82rem;
    color: var(--nk-text-muted);
  }

  .nk-q-pop-foot {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 0.4rem;
    padding-top: 0.55rem;
    border-top: 1px solid var(--nk-hairline, var(--nk-border));
  }

  .nk-q-pop-foot--split {
    justify-content: space-between;
  }
</style>

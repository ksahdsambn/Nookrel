<script lang="ts">
  export interface PivotValueField {
    field: string;
    agg: "sum" | "count" | "average" | "min" | "max";
    label?: string | null;
  }
  export interface PivotEvaluated {
    pivot_uid: string;
    sheet_uid: string;
    name: string;
    source_sheet_uid: string;
    source_range: string;
    row_field: string;
    value_fields: PivotValueField[];
    available_fields: string[];
    headers: string[];
    rows: Array<Array<string | number>>;
    grand_total: Array<string | number>;
  }

  let {
    pivots,
    canWrite,
    busy,
    ft,
    onSavePivot,
    onDeletePivot,
    onRefreshPivots,
  }: {
    pivots: PivotEvaluated[];
    canWrite: boolean;
    busy: boolean;
    ft: (key: string, params?: Record<string, string>) => string;
    onSavePivot: (payload: {
      pivot_uid: string;
      name: string;
      source_range: string;
      row_field: string;
      value_fields: PivotValueField[];
    }) => Promise<void>;
    onDeletePivot: (pivotUid: string) => Promise<void>;
    onRefreshPivots: () => Promise<void>;
  } = $props();

  let editingUid = $state("");
  let pivotName = $state("");
  let sourceRange = $state("A1:D7");
  let rowField = $state("Category");
  let valField = $state("Cost");
  let agg = $state<"sum" | "count" | "average" | "min" | "max">("sum");

  function loadLayout(pv: PivotEvaluated): void {
    editingUid = pv.pivot_uid;
    pivotName = pv.name;
    sourceRange = pv.source_range;
    rowField = pv.row_field;
    valField = pv.value_fields[0]?.field ?? "Cost";
    agg = pv.value_fields[0]?.agg ?? "sum";
  }

  async function submitPivot(e: Event): Promise<void> {
    e.preventDefault();
    if (!pivotName.trim() || !sourceRange.trim() || !rowField.trim() || !valField.trim()) return;
    await onSavePivot({
      pivot_uid: editingUid,
      name: pivotName.trim(),
      source_range: sourceRange.trim(),
      row_field: rowField.trim(),
      value_fields: [{ field: valField.trim(), agg }],
    });
    editingUid = "";
    pivotName = "";
  }
</script>

<section class="nk-card" style="margin-top: 0.75rem;" data-testid="wb-pivot-panel">
  <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
    <h3 style="margin: 0; font-size: 0.95rem;">{ft("workbooks.pivot.title")}</h3>
    <button type="button" class="nk-button" disabled={busy} data-testid="wb-pivot-refresh-btn" onclick={() => void onRefreshPivots()}>
      {ft("workbooks.pivot.refresh")}
    </button>
  </div>

  {#if canWrite}
    <form class="nk-row" style="gap: 0.35rem; flex-wrap: wrap; margin-bottom: 0.6rem;" onsubmit={submitPivot}>
      <input
        class="nk-input"
        style="max-width: 9rem; padding: 0.2rem 0.4rem;"
        type="text"
        aria-label={ft("workbooks.pivot.name_ph")}
        placeholder={ft("workbooks.pivot.name_ph")}
        data-testid="wb-pivot-name-input"
        bind:value={pivotName}
      />
      <input
        class="nk-input"
        style="max-width: 7.5rem; padding: 0.2rem 0.4rem;"
        type="text"
        aria-label={ft("workbooks.pivot.range_ph")}
        placeholder={ft("workbooks.pivot.range_ph")}
        data-testid="wb-pivot-range-input"
        bind:value={sourceRange}
      />
      <input
        class="nk-input"
        style="max-width: 8rem; padding: 0.2rem 0.4rem;"
        type="text"
        aria-label={ft("workbooks.pivot.row_field_ph")}
        placeholder={ft("workbooks.pivot.row_field_ph")}
        data-testid="wb-pivot-row-input"
        bind:value={rowField}
      />
      <input
        class="nk-input"
        style="max-width: 8rem; padding: 0.2rem 0.4rem;"
        type="text"
        aria-label={ft("workbooks.pivot.val_field_ph")}
        placeholder={ft("workbooks.pivot.val_field_ph")}
        data-testid="wb-pivot-val-input"
        bind:value={valField}
      />
      <select
        class="nk-input"
        style="max-width: 8.5rem; padding: 0.2rem 0.4rem;"
        aria-label={ft("workbooks.pivot.title")}
        data-testid="wb-pivot-agg-select"
        bind:value={agg}
      >
        <option value="sum">{ft("workbooks.pivot.agg_sum")}</option>
        <option value="count">{ft("workbooks.pivot.agg_count")}</option>
        <option value="average">{ft("workbooks.pivot.agg_average")}</option>
        <option value="min">{ft("workbooks.pivot.agg_min")}</option>
        <option value="max">{ft("workbooks.pivot.agg_max")}</option>
      </select>
      <button type="submit" class="nk-button nk-button-primary" disabled={busy} data-testid="wb-pivot-save-btn">
        {ft("workbooks.pivot.save")}
      </button>
    </form>
  {/if}

  {#each pivots as pv (pv.pivot_uid)}
    <div class="nk-card" style="margin-bottom: 0.5rem;" data-testid="wb-pivot-card" data-pivot-uid={pv.pivot_uid}>
      <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.35rem;">
        <strong>{pv.name} ({pv.source_range})</strong>
        {#if canWrite}
          <div class="nk-row" style="gap: 0.25rem;">
            <button type="button" class="nk-button" data-testid="wb-pivot-edit-btn" onclick={() => loadLayout(pv)}>
              {ft("workbooks.pivot.edit")}
            </button>
            <button type="button" class="nk-button" data-testid="wb-pivot-del-btn" onclick={() => void onDeletePivot(pv.pivot_uid)}>
              {ft("workbooks.pivot.delete")}
            </button>
          </div>
        {/if}
      </div>
      <table class="nk-table" data-testid="wb-pivot-table">
        <thead>
          <tr>
            {#each pv.headers as h, i (i)}
              <th scope="col">{h}</th>
            {/each}
          </tr>
        </thead>
        <tbody>
          {#each pv.rows as row, ri (ri)}
            <tr>
              {#each row as cell, ci (ci)}
                <td>{cell}</td>
              {/each}
            </tr>
          {/each}
          {#if pv.grand_total.length > 0}
            <tr style="font-weight: 700;">
              <td>{ft("workbooks.pivot.grand_total")}</td>
              {#each pv.grand_total.slice(1) as cell, ci (ci)}
                <td>{cell}</td>
              {/each}
            </tr>
          {/if}
        </tbody>
      </table>
    </div>
  {/each}
</section>

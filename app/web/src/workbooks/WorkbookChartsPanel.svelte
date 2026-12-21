<script lang="ts">
  export interface ChartPoint {
    category: string;
    value: number;
  }
  export interface ChartEvaluated {
    chart_uid: string;
    sheet_uid: string;
    chart_type: "column" | "line" | "pie";
    title: string;
    source_sheet_uid: string;
    category_range: string;
    value_range: string;
    points: ChartPoint[];
  }
  export interface WorkbookImage {
    image_uid: string;
    sheet_uid: string;
    anchor_cell: string;
    alt_text: string;
    data_url?: string | null;
    width: number;
    height: number;
  }

  let {
    charts,
    images,
    canWrite,
    busy,
    ft,
    onSaveChart,
    onDeleteChart,
    onAddImage,
  }: {
    charts: ChartEvaluated[];
    images: WorkbookImage[];
    canWrite: boolean;
    busy: boolean;
    ft: (key: string, params?: Record<string, string>) => string;
    onSaveChart: (payload: {
      chart_uid: string;
      chart_type: "column" | "line" | "pie";
      title: string;
      category_range: string;
      value_range: string;
    }) => Promise<void>;
    onDeleteChart: (chartUid: string) => Promise<void>;
    onAddImage: (altText: string) => Promise<void>;
  } = $props();

  let editingUid = $state("");
  let chartType = $state<"column" | "line" | "pie">("column");
  let chartTitle = $state("");
  let catRange = $state("A1:A3");
  let valRange = $state("B1:B3");
  let imgAlt = $state("");

  const COLORS = ["#2563eb", "#16a34a", "#ea580c", "#9333ea", "#0891b2", "#dc2626"];

  function loadForEdit(ch: ChartEvaluated): void {
    editingUid = ch.chart_uid;
    chartType = ch.chart_type;
    chartTitle = ch.title;
    catRange = ch.category_range;
    valRange = ch.value_range;
  }

  async function submitChart(e: Event): Promise<void> {
    e.preventDefault();
    if (!chartTitle.trim() || !catRange.trim() || !valRange.trim()) return;
    await onSaveChart({
      chart_uid: editingUid,
      chart_type: chartType,
      title: chartTitle.trim(),
      category_range: catRange.trim(),
      value_range: valRange.trim(),
    });
    editingUid = "";
    chartTitle = "";
  }

  async function submitImage(e: Event): Promise<void> {
    e.preventDefault();
    if (!imgAlt.trim()) return;
    await onAddImage(imgAlt.trim());
    imgAlt = "";
  }

  function maxVal(pts: ChartPoint[]): number {
    const m = Math.max(0, ...pts.map((p) => Math.abs(p.value)));
    return m > 0 ? m : 1;
  }

  function linePointsAttr(pts: ChartPoint[]): string {
    const max = maxVal(pts);
    const step = pts.length > 1 ? 220 / (pts.length - 1) : 0;
    return pts
      .map((p, i) => {
        const x = 30 + i * step;
        const y = 115 - (Math.max(0, p.value) / max) * 90;
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(" ");
  }

  function pieSlices(pts: ChartPoint[]): Array<{ d: string; color: string; label: string; value: number }> {
    const total = pts.reduce((acc, p) => acc + Math.max(0, p.value), 0);
    if (total <= 0) return [];
    let angle = -Math.PI / 2;
    return pts.map((p, idx) => {
      const frac = Math.max(0, p.value) / total;
      const nextAngle = angle + frac * Math.PI * 2;
      const r = 48;
      const cx = 65;
      const cy = 65;
      const x1 = cx + r * Math.cos(angle);
      const y1 = cy + r * Math.sin(angle);
      const x2 = cx + r * Math.cos(nextAngle);
      const y2 = cy + r * Math.sin(nextAngle);
      const large = frac > 0.5 ? 1 : 0;
      const d =
        frac >= 0.9999
          ? `M ${cx} ${cy - r} A ${r} ${r} 0 1 1 ${cx - 0.01} ${cy - r} Z`
          : `M ${cx} ${cy} L ${x1.toFixed(1)} ${y1.toFixed(1)} A ${r} ${r} 0 ${large} 1 ${x2.toFixed(1)} ${y2.toFixed(1)} Z`;
      angle = nextAngle;
      return {
        d,
        color: COLORS[idx % COLORS.length] ?? "#2563eb",
        label: p.category,
        value: p.value,
      };
    });
  }
</script>

<section class="nk-card" style="margin-top: 0.75rem;" data-testid="wb-charts-panel">
  <h3 style="margin: 0 0 0.5rem 0; font-size: 0.95rem;">{ft("workbooks.charts.title")}</h3>
  {#if canWrite}
    <form class="nk-row" style="gap: 0.35rem; flex-wrap: wrap; margin-bottom: 0.6rem;" onsubmit={submitChart}>
      <select
        class="nk-input"
        style="max-width: 8.5rem; padding: 0.2rem 0.4rem;"
        aria-label={ft("workbooks.charts.title")}
        data-testid="wb-chart-type-select"
        bind:value={chartType}
      >
        <option value="column">{ft("workbooks.charts.type_column")}</option>
        <option value="line">{ft("workbooks.charts.type_line")}</option>
        <option value="pie">{ft("workbooks.charts.type_pie")}</option>
      </select>
      <input
        class="nk-input"
        style="max-width: 10rem; padding: 0.2rem 0.4rem;"
        type="text"
        aria-label={ft("workbooks.charts.chart_title_ph")}
        placeholder={ft("workbooks.charts.chart_title_ph")}
        data-testid="wb-chart-title-input"
        bind:value={chartTitle}
      />
      <input
        class="nk-input"
        style="max-width: 8rem; padding: 0.2rem 0.4rem;"
        type="text"
        aria-label={ft("workbooks.charts.cat_range_ph")}
        placeholder={ft("workbooks.charts.cat_range_ph")}
        data-testid="wb-chart-cat-input"
        bind:value={catRange}
      />
      <input
        class="nk-input"
        style="max-width: 8rem; padding: 0.2rem 0.4rem;"
        type="text"
        aria-label={ft("workbooks.charts.val_range_ph")}
        placeholder={ft("workbooks.charts.val_range_ph")}
        data-testid="wb-chart-val-input"
        bind:value={valRange}
      />
      <button type="submit" class="nk-button nk-button-primary" disabled={busy} data-testid="wb-chart-save-btn">
        {ft("workbooks.charts.save_chart")}
      </button>
    </form>

    <form class="nk-row" style="gap: 0.35rem; flex-wrap: wrap; margin-bottom: 0.6rem;" onsubmit={submitImage}>
      <input
        class="nk-input"
        style="max-width: 12rem; padding: 0.2rem 0.4rem;"
        type="text"
        aria-label={ft("workbooks.charts.image_alt_ph")}
        placeholder={ft("workbooks.charts.image_alt_ph")}
        data-testid="wb-image-alt-input"
        bind:value={imgAlt}
      />
      <button type="submit" class="nk-button" disabled={busy} data-testid="wb-image-add-btn">
        {ft("workbooks.charts.add_image")}
      </button>
    </form>
  {/if}

  {#if charts.length > 0}
    <div style="display: grid; grid-template-columns: repeat(auto-fill, minmax(280px, 1fr)); gap: 0.75rem;">
      {#each charts as ch (ch.chart_uid)}
        <div class="nk-card" data-testid={`wb-chart-card-${ch.chart_type}`} data-chart-uid={ch.chart_uid}>
          <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.35rem;">
            <strong>{ch.title}</strong>
            {#if canWrite}
              <div class="nk-row" style="gap: 0.25rem;">
                <button
                  type="button"
                  class="nk-button"
                  data-testid={`wb-chart-edit-${ch.chart_type}`}
                  onclick={() => loadForEdit(ch)}
                >
                  {ft("workbooks.charts.edit_chart")}
                </button>
                <button
                  type="button"
                  class="nk-button"
                  data-testid={`wb-chart-del-${ch.chart_type}`}
                  onclick={() => void onDeleteChart(ch.chart_uid)}
                >
                  {ft("workbooks.charts.delete_chart")}
                </button>
              </div>
            {/if}
          </div>
          <svg
            width="280"
            height="140"
            viewBox="0 0 280 140"
            role="img"
            aria-label={ch.title}
            data-testid={`wb-chart-svg-${ch.chart_type}`}
          >
            {#if ch.chart_type === "column"}
              {@const max = maxVal(ch.points)}
              {#each ch.points as pt, i (i)}
                {@const h = (Math.max(0, pt.value) / max) * 88}
                {@const x = 22 + i * 76}
                <rect x={x} y={112 - h} width="44" height={h} fill={COLORS[i % COLORS.length]} />
                <text x={x + 22} y="128" text-anchor="middle" font-size="10">{pt.category}</text>
                <text x={x + 22} y={108 - h} text-anchor="middle" font-size="10">{pt.value}</text>
              {/each}
            {:else if ch.chart_type === "line"}
              {@const max = maxVal(ch.points)}
              {@const step = ch.points.length > 1 ? 220 / (ch.points.length - 1) : 0}
              <polyline fill="none" stroke="#2563eb" stroke-width="2" points={linePointsAttr(ch.points)} />
              {#each ch.points as pt, i (i)}
                {@const x = 30 + i * step}
                {@const y = 115 - (Math.max(0, pt.value) / max) * 90}
                <circle cx={x} cy={y} r="4" fill="#2563eb" />
                <text x={x} y="132" text-anchor="middle" font-size="10">{pt.category}:{pt.value}</text>
              {/each}
            {:else}
              {#each pieSlices(ch.points) as sl, i (i)}
                <path d={sl.d} fill={sl.color} />
                <text x="135" y={28 + i * 22} font-size="11" fill={sl.color}>
                  {sl.label}: {sl.value}
                </text>
              {/each}
            {/if}
          </svg>
        </div>
      {/each}
    </div>
  {/if}

  {#if images.length > 0}
    <div class="nk-row" style="gap: 0.5rem; margin-top: 0.5rem; flex-wrap: wrap;" data-testid="wb-images-list">
      {#each images as img (img.image_uid)}
        <figure style="margin: 0; border: 1px solid var(--nk-border, #ddd); padding: 0.35rem; border-radius: 4px;">
          {#if img.data_url}
            <img src={img.data_url} alt={img.alt_text} width={img.width} height={img.height} />
          {/if}
          <figcaption style="font-size: 0.8rem;">{img.alt_text} ({img.anchor_cell})</figcaption>
        </figure>
      {/each}
    </div>
  {/if}
</section>

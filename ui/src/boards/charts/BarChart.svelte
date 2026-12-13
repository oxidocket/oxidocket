<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Grouped columns per category (velocity: committed and completed per
  // sprint), with an optional average reference line. Hover or arrow keys
  // read a whole group.
  import { formatTick, linear, niceMax, ticks } from '../../lib/charts/scale.js';

  /**
   * @type {{ categories: string[], series: Array<{ id: string, name: string, values: number[], color: string }>,
   *          max: number, average?: number|null, averageLabel?: string, unit?: string, label: string, height?: number }}
   */
  let { categories, series, max, average = null, averageLabel = 'Average', unit = '', label, height = 260 } = $props();

  let width = $state(640);
  const pad = { top: 14, right: 92, bottom: 28, left: 44 };
  const plotW = $derived(Math.max(120, width - pad.left - pad.right));
  const plotH = $derived(height - pad.top - pad.bottom);
  const top = $derived(niceMax(Math.max(max, average ?? 0)));
  const ys = $derived(linear([0, top], [plotH, 0]));
  const band = $derived(plotW / Math.max(1, categories.length));
  const barW = $derived(Math.min(24, (band * 0.7 - 2 * (series.length - 1)) / series.length));
  const groupW = $derived(barW * series.length + 2 * (series.length - 1));
  const barX = (ci, si) => ci * band + (band - groupW) / 2 + si * (barW + 2);

  /** A column with a 4px rounded top, square at the baseline. */
  function column(x, v) {
    const y = ys(v);
    const h = plotH - y;
    if (h <= 0) return '';
    const r = Math.min(4, h, barW / 2);
    return `M${x},${plotH}V${y + r}Q${x},${y} ${x + r},${y}H${x + barW - r}Q${x + barW},${y} ${x + barW},${y + r}V${plotH}Z`;
  }

  let hover = $state(-1);
  function move(e) {
    const r = e.currentTarget.getBoundingClientRect();
    hover = Math.max(0, Math.min(categories.length - 1, Math.floor((e.clientX - r.left) / band)));
  }
  function key(e) {
    const n = categories.length;
    const next = e.key === 'ArrowRight' ? Math.min(n - 1, hover + 1) : e.key === 'ArrowLeft' ? Math.max(0, hover - 1) : e.key === 'Home' ? 0 : e.key === 'End' ? n - 1 : null;
    if (next == null || !n) return;
    e.preventDefault();
    hover = next;
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div
  class="chart"
  bind:clientWidth={width}
  role="group"
  tabindex="0"
  aria-label="{label}. Use the left and right arrow keys to read values."
  onfocus={() => (hover = Math.max(0, hover))}
  onblur={() => (hover = -1)}
  onkeydown={key}
>
  <svg {width} {height} aria-hidden="true">
    <g transform="translate({pad.left},{pad.top})">
      {#each ticks(top) as t (t)}
        <line class="grid" x1="0" x2={plotW} y1={ys(t)} y2={ys(t)} />
        <text class="tick" x="-8" y={ys(t)} dy="0.32em" text-anchor="end">{formatTick(t)}</text>
      {/each}
      {#each categories as c, ci (ci)}
        {#if hover === ci}<rect class="hl" x={ci * band} width={band} height={plotH} />{/if}
        {#each series as s, si (s.id)}
          <path d={column(barX(ci, si), s.values[ci])} fill={s.color} />
        {/each}
        <text class="tick" x={ci * band + band / 2} y={plotH + 18} text-anchor="middle">{c.length > 14 ? `${c.slice(0, 13)}…` : c}</text>
      {/each}
      <line class="axis" x1="0" x2={plotW} y1={plotH} y2={plotH} />
      {#if average != null && average > 0}
        <line class="ref" x1="0" x2={plotW} y1={ys(average)} y2={ys(average)} />
        <text class="end-label" x={plotW + 8} y={ys(average)} dy="0.32em">{averageLabel} <tspan class="muted">{formatTick(average)}</tspan></text>
      {/if}
      <rect class="hit" width={plotW} height={plotH} role="presentation" onpointermove={move} onpointerleave={() => (hover = -1)} />
    </g>
  </svg>
  {#if hover >= 0 && categories[hover] != null}
    <div class="tip" role="status" style:left="{Math.min(pad.left + hover * band + band / 2 + 8, width - 190)}px" style:top="{pad.top}px">
      <div class="tip-title">{categories[hover]}</div>
      {#each series as s, i (i)}
        <div class="tip-row"><span class="key" style:background={s.color}></span><strong>{formatTick(s.values[hover])}{unit ? ` ${unit}` : ''}</strong><span>{s.name}</span></div>
      {/each}
    </div>
  {/if}
</div>

<style>
  .chart {
    position: relative;
    width: 100%;
  }
  .chart:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 4px;
    border-radius: var(--radius-sm);
  }
  svg {
    display: block;
    overflow: visible;
  }
  .grid {
    stroke: var(--border);
  }
  .axis {
    stroke: var(--border-strong);
  }
  .ref {
    stroke: var(--text-muted);
    stroke-width: 1.25;
    opacity: 0.7;
  }
  .hl {
    fill: var(--surface-2);
  }
  .tick {
    fill: var(--text-muted);
    font-size: 11px;
    font-variant-numeric: tabular-nums;
  }
  .end-label {
    fill: var(--text);
    font-size: 12px;
  }
  .muted {
    fill: var(--text-muted);
  }
  .hit {
    fill: transparent;
  }
  .tip {
    position: absolute;
    z-index: 2;
    min-width: 150px;
    padding: var(--space-2) var(--space-2-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--surface);
    box-shadow: var(--shadow-2);
    font-size: var(--text-xs);
    pointer-events: none;
  }
  .tip-title {
    margin-bottom: 4px;
    color: var(--text-muted);
  }
  .tip-row {
    display: flex;
    align-items: center;
    gap: 6px;
    line-height: 1.6;
  }
  .tip-row strong {
    font-variant-numeric: tabular-nums;
  }
  .tip-row span:last-child {
    color: var(--text-muted);
  }
  .key {
    width: 10px;
    height: 10px;
    border-radius: 2px;
  }
</style>

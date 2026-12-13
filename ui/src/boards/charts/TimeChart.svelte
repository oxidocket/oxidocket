<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A chart over days: lines (with reference lines such as the ideal
  // burndown), stacked bands (cumulative flow) or points (cycle time).
  // Plain SVG; a crosshair snaps to the nearest day (points: the nearest
  // point) and shows every value there. Keyboard: focus the plot and use
  // the arrow keys. The table view (in ChartCard) carries every value too.
  import { parseIso } from '../../lib/dates.js';
  import { bandPath, formatTick, linePath, linear, nearestIndex, niceMax, spreadLabels, ticks } from '../../lib/charts/scale.js';

  /**
   * @type {{ x?: string[], series?: Array<{ id: string, name: string, values: (number|null)[], color?: string, reference?: boolean, area?: boolean }>,
   *          layers?: Array<{ id: string, name: string, values: number[], base: number[], top: number[], color: string }>,
   *          points?: Array<{ id: string, x: string, y: number, [k: string]: any }>, pointColor?: string,
   *          lines?: Array<{ id: string, label: string, y: number }>, max: number, unit?: string, label: string,
   *          height?: number, today?: string, format?: (v: number) => string, pointText?: (p: any) => string }}
   */
  let { x = [], series = [], layers = [], points = [], pointColor = 'var(--viz-1)', lines = [], max, unit = '', label, height = 260, today, format = formatTick, pointText } = $props();

  let width = $state(640);
  const pad = { top: 14, right: 92, bottom: 28, left: 44 };
  const plotW = $derived(Math.max(120, width - pad.left - pad.right));
  const plotH = $derived(height - pad.top - pad.bottom);
  const day = (iso) => parseIso(iso)?.getTime() ?? 0;
  const allDays = $derived(points.length ? [...new Set([...x, ...points.map((p) => p.x)])].sort() : x);
  const xs = $derived(linear([day(allDays[0] ?? '1970-01-01'), day(allDays.at(-1) ?? '1970-01-01')], [0, plotW]));
  const top = $derived(niceMax(max));
  const ys = $derived(linear([0, top], [plotH, 0]));
  const xpos = $derived(x.map((d) => xs(day(d))));
  const yTicks = $derived(ticks(top));
  const xTicks = $derived.by(() => {
    const n = allDays.length;
    if (!n) return [];
    const want = Math.max(2, Math.min(n, Math.floor(plotW / 84)));
    const step = Math.max(1, Math.round((n - 1) / (want - 1)));
    const out = [];
    for (let i = 0; i < n; i += step) out.push(allDays[i]);
    if (out.at(-1) !== allDays.at(-1) && n > 1) {
      // The last day always gets a label; drop the one before if they would touch.
      if (out.length > 1 && xs(day(allDays.at(-1))) - xs(day(out.at(-1))) < 64) out.pop();
      out.push(allDays.at(-1));
    }
    return out;
  });
  const short = (iso) => parseIso(iso)?.toLocaleDateString('en-US', { month: 'short', day: 'numeric' }) ?? iso;

  // Direct labels at the end of each line (sparing: at most four).
  const ends = $derived(
    series.length <= 4
      ? series
          .map((s) => {
            const i = s.values.findLastIndex((v) => v != null);
            return i < 0 ? null : { id: s.id, name: s.name, v: s.values[i], x: xpos[i], y: ys(s.values[i]), reference: s.reference };
          })
          .filter(Boolean)
      : [],
  );
  // Bands are named at their right end too (identity never rests on colour alone).
  const bandEnds = $derived(
    layers
      .map((l) => {
        const i = l.values.length - 1;
        return i < 0 || !(l.values[i] > 0) ? null : { id: l.id, name: l.name, v: l.values[i], x: plotW, y: (ys(l.top[i]) + ys(l.base[i])) / 2, band: true };
      })
      .filter(Boolean),
  );
  // Labels never overlap: moved apart, keeping their order.
  const endLabels = $derived.by(() => {
    const all = [...ends, ...bandEnds];
    const ly = spreadLabels(all.map((e) => e.y), 14);
    return all.map((e, i) => ({ ...e, ly: ly[i] }));
  });

  // ------------------------------------------------------------ crosshair
  let hover = $state(-1);
  let hoverPoint = $state(-1);
  /** @type {SVGRectElement} */ let hitArea = $state();

  function move(e) {
    const r = hitArea.getBoundingClientRect();
    const px = e.clientX - r.left;
    const py = e.clientY - r.top;
    if (points.length) {
      let best = -1;
      let dist = 24 ** 2;
      points.forEach((p, i) => {
        const d = (xs(day(p.x)) - px) ** 2 + (ys(p.y) - py) ** 2;
        if (d < dist) (dist = d), (best = i);
      });
      hoverPoint = best;
    } else hover = nearestIndex(xpos, px);
  }
  function key(e) {
    const n = points.length || x.length;
    if (!n) return;
    const cur = points.length ? hoverPoint : hover;
    const next = e.key === 'ArrowRight' ? Math.min(n - 1, cur + 1) : e.key === 'ArrowLeft' ? Math.max(0, cur < 0 ? 0 : cur - 1) : e.key === 'Home' ? 0 : e.key === 'End' ? n - 1 : null;
    if (next == null) return;
    e.preventDefault();
    if (points.length) hoverPoint = next;
    else hover = next;
  }
  const leave = () => ((hover = -1), (hoverPoint = -1));

  const tip = $derived.by(() => {
    if (points.length && hoverPoint >= 0) {
      const p = points[hoverPoint];
      return { x: xs(day(p.x)), y: ys(p.y), title: short(p.x), rows: [{ color: pointColor, name: pointText ? pointText(p) : '', value: format(p.y) }] };
    }
    if (hover < 0) return null;
    const rows = layers.length
      ? [...layers].reverse().map((l) => ({ color: l.color, name: l.name, value: format(l.values[hover] ?? 0) }))
      : series.map((s) => ({ color: s.color, name: s.name, value: s.values[hover] == null ? '–' : format(s.values[hover]), reference: s.reference }));
    return { x: xpos[hover], y: null, title: short(x[hover]), rows };
  });
</script>

<!-- Focus the chart and use the arrow keys to read the values one day (or point) at a time. -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div
  class="chart"
  bind:clientWidth={width}
  role="group"
  tabindex="0"
  aria-label="{label}. Use the left and right arrow keys to read values."
  onfocus={() => (points.length ? (hoverPoint = Math.max(0, hoverPoint)) : (hover = Math.max(0, hover)))}
  onblur={leave}
  onkeydown={key}
>
  <svg {width} {height} aria-hidden="true">
    <g transform="translate({pad.left},{pad.top})">
      {#each yTicks as t (t)}
        <line class="grid" x1="0" x2={plotW} y1={ys(t)} y2={ys(t)} />
        <text class="tick" x="-8" y={ys(t)} dy="0.32em" text-anchor="end">{formatTick(t)}</text>
      {/each}
      <line class="axis" x1="0" x2={plotW} y1={plotH} y2={plotH} />
      {#each xTicks as d (d)}
        <text class="tick" x={xs(day(d))} y={plotH + 18} text-anchor={d === allDays[0] ? 'start' : d === allDays.at(-1) ? 'end' : 'middle'}>{short(d)}</text>
      {/each}
      {#if today && day(today) >= day(allDays[0] ?? today) && day(today) <= day(allDays.at(-1) ?? today)}
        <line class="today" x1={xs(day(today))} x2={xs(day(today))} y1="0" y2={plotH} />
        <text class="tick" x={xs(day(today)) + 4} y={plotH - 6}>Today</text>
      {/if}

      {#each layers as l (l.id)}
        <path class="band" d={bandPath(xpos, l.top.map(ys), l.base.map(ys))} fill={l.color} />
      {/each}

      {#each series as s (s.id)}
        {#if s.area}<path class="area" d={bandPath(xpos, s.values.map((v) => (v == null ? null : ys(v))), s.values.map(() => ys(0)))} fill={s.color} />{/if}
        <path class="line" class:reference={s.reference} d={linePath(xpos.map((px, i) => [px, s.values[i] == null ? null : ys(s.values[i])]))} stroke={s.reference ? undefined : s.color} />
      {/each}
      {#each ends as e (e.id)}
        {#if !e.reference}<circle class="dot" cx={e.x} cy={e.y} r="4" fill={series.find((s) => s.id === e.id)?.color} />{/if}
      {/each}
      {#each endLabels as e (e.id)}
        <text class="end-label" x={e.x + 8} y={e.ly} dy="0.32em">{e.name} <tspan class="end-value">{format(e.v)}</tspan></text>
      {/each}

      {#each lines as l (l.id)}
        <line class="ref" x1="0" x2={plotW} y1={ys(l.y)} y2={ys(l.y)} />
        <text class="end-label" x={plotW + 8} y={ys(l.y)} dy="0.32em">{l.label}</text>
      {/each}
      {#each points as p, i (p.id)}
        <circle class="dot" class:on={i === hoverPoint} cx={xs(day(p.x))} cy={ys(p.y)} r="4" fill={pointColor} />
      {/each}

      {#if tip && tip.y == null}<line class="cross" x1={tip.x} x2={tip.x} y1="0" y2={plotH} />{/if}
      {#if tip && hover >= 0}
        {#each series.filter((s) => !s.reference && s.values[hover] != null) as s (s.id)}
          <circle class="dot" cx={xpos[hover]} cy={ys(s.values[hover])} r="4" fill={s.color} />
        {/each}
      {/if}

      <rect bind:this={hitArea} class="hit" width={plotW} height={plotH} role="presentation" onpointermove={move} onpointerleave={leave} />
    </g>
  </svg>
  {#if tip}
    <div class="tip" role="status" style:left="{Math.min(pad.left + tip.x + 12, width - 190)}px" style:top="{tip.y == null ? pad.top : pad.top + tip.y - 12}px">
      <div class="tip-title">{tip.title}</div>
      {#each tip.rows as r, i (i)}
        <div class="tip-row"><span class="key" class:reference={r.reference} style:background={r.reference ? undefined : r.color}></span><strong>{r.value}{unit ? ` ${unit}` : ''}</strong><span>{r.name}</span></div>
      {/each}
    </div>
  {/if}
</div>

<style>
  .chart {
    position: relative;
    width: 100%;
  }
  svg {
    display: block;
    overflow: visible;
  }
  .grid {
    stroke: var(--border);
    stroke-width: 1;
  }
  .axis {
    stroke: var(--border-strong);
    stroke-width: 1;
  }
  .today {
    stroke: var(--border-strong);
    stroke-width: 1;
  }
  .tick {
    fill: var(--text-muted);
    font-size: 11px;
    font-variant-numeric: tabular-nums;
  }
  .line {
    fill: none;
    stroke-width: 2;
    stroke-linejoin: round;
    stroke-linecap: round;
  }
  .line.reference,
  .ref {
    stroke: var(--text-muted);
    stroke-width: 1.25;
    opacity: 0.7;
  }
  .area {
    opacity: 0.1;
  }
  .band {
    stroke: var(--surface);
    stroke-width: 2;
    stroke-linejoin: round;
  }
  .dot {
    stroke: var(--surface);
    stroke-width: 2;
  }
  .dot.on {
    r: 6;
  }
  .end-label {
    fill: var(--text);
    font-size: 12px;
  }
  .end-value {
    fill: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  .cross {
    stroke: var(--text-muted);
    stroke-width: 1;
  }
  .hit {
    fill: transparent;
    cursor: crosshair;
  }
  .chart:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 4px;
    border-radius: var(--radius-sm);
  }
  .tip {
    position: absolute;
    z-index: 2;
    min-width: 150px;
    max-width: 220px;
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
    color: var(--text);
    font-variant-numeric: tabular-nums;
  }
  .tip-row span:last-child {
    color: var(--text-muted);
  }
  .key {
    width: 12px;
    height: 2px;
    border-radius: 1px;
  }
  .key.reference {
    background: var(--text-muted);
  }
</style>

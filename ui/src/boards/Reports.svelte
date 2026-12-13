<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Board reports. One row of filters scopes every chart below it: the time
  // zone the days are counted in, and (scrum) the sprint and the unit, or
  // (flow) the date range. Each chart has a table view with every value.
  import { untrack } from 'svelte';
  import Select from '../components/Select.svelte';
  import ChartCard from './charts/ChartCard.svelte';
  import TimeChart from './charts/TimeChart.svelte';
  import BarChart from './charts/BarChart.svelte';
  import DataTable from './charts/DataTable.svelte';
  import { api } from '../lib/api.js';
  import { addDays } from '../lib/dates.js';
  import { formatTick } from '../lib/charts/scale.js';
  import { burndownChart, burnupChart, cfdChart, cycleChart, formatHours, velocityChart } from '../lib/charts/reports.js';
  import { todayIso } from '../lib/board/sprints.js';
  import { errorText } from '../state/issues.svelte.js';
  import { session } from '../state/session.svelte.js';

  /** @type {{ board: any, sprints: any[] }} */
  let { board, sprints } = $props();

  const scrum = $derived(board.kind === 'scrum');
  const browserTz = Intl.DateTimeFormat().resolvedOptions().timeZone;
  let tz = $state(session.prefs?.timezone || browserTz || 'UTC');
  const zones = (() => {
    try {
      return Intl.supportedValuesOf('timeZone');
    } catch {
      return [browserTz, 'UTC'];
    }
  })();
  const tzOptions = $derived([...new Set([tz, browserTz, 'UTC', ...zones])].filter(Boolean).map((z) => ({ value: z, label: z.replaceAll('_', ' ') })));

  const reportable = $derived(sprints.filter((s) => s.state !== 'future').toReversed());
  let sprintId = $state(null);
  $effect(() => {
    if (!sprintId || !reportable.some((s) => s.id === sprintId)) sprintId = (reportable.find((s) => s.state === 'active') ?? reportable[0])?.id ?? null;
  });
  const sprint = $derived(reportable.find((s) => s.id === sprintId) ?? null);
  let unit = $state('points');
  let days = $state(30);

  /** A report's state; the previous data stays (dimmed) while reloading. */
  const report = () => ({ status: 'loading', data: null, error: '', reloading: false });
  let burndown = $state(report());
  let burnup = $state(report());
  let velocity = $state(report());
  let cfd = $state(report());
  let cycle = $state(report());

  async function fetchInto(target, path, isEmpty, build) {
    target.reloading = target.status === 'ready';
    if (target.status !== 'ready') target.status = 'loading';
    try {
      const raw = await api.get(path);
      target.data = build(raw);
      target.status = isEmpty(raw) ? 'empty' : 'ready';
      target.error = '';
    } catch (e) {
      target.status = 'error';
      target.error = errorText(e);
    } finally {
      target.reloading = false;
    }
  }

  const q = (o) => new URLSearchParams(Object.entries(o).filter(([, v]) => v != null && v !== '')).toString();
  // Each report reloads when its own inputs change, and only then: the
  // fetches run untracked (they read and write the reports' own state).
  $effect(() => {
    if (!scrum || !sprint) return;
    const params = q({ unit, tz });
    const { id, start_date: start } = sprint;
    untrack(() => {
      const noDays = (r) => !r.points.length && !start;
      fetchInto(burndown, `/sprints/${id}/burndown?${params}`, noDays, (r) => burndownChart(r, start));
      fetchInto(burnup, `/sprints/${id}/burnup?${params}`, noDays, (r) => burnupChart(r, start));
    });
  });
  $effect(() => {
    if (!scrum) return;
    const u = unit;
    const path = `/boards/${board.id}/velocity`;
    untrack(() => fetchInto(velocity, path, (r) => !r.sprints.length, (r) => velocityChart(r, u)));
  });
  $effect(() => {
    const params = q({ from: addDays(todayIso(), -(days - 1)), tz });
    const id = board.id;
    untrack(() => {
      fetchInto(cfd, `/boards/${id}/cfd?${params}`, (r) => !r.dates.length, cfdChart);
      fetchInto(cycle, `/boards/${id}/cycle-time?${params}`, (r) => !r.issues.length, (r) => ({ ...cycleChart(r), raw: r }));
    });
  });

  const colored = (series, colors) => series.map((s) => ({ ...s, color: colors[s.id] }));
  const BURN = { remaining: 'var(--viz-1)', completed: 'var(--viz-1)', scope: 'var(--viz-2)', committed: 'var(--viz-2)' };
  const unitLabel = $derived(unit === 'points' ? 'pts' : 'issues');
  const fmt = (v) => (v == null ? '–' : formatTick(v));
  const legendOf = (series, kinds = 'line') => series.map((s) => ({ name: s.name, color: s.color, kind: s.reference ? 'reference' : kinds }));
  const cf = $derived(cfd.data);
  // Bands keep their slot by column position (done first), so colors follow the column.
  const bands = $derived(cf ? cf.layers.map((l, i) => ({ ...l, color: `var(--viz-${i + 1})` })) : []);
  const cy = $derived(cycle.data);
  const short = (iso) => new Date(`${iso}T00:00:00`).toLocaleDateString('en-US', { month: 'short', day: 'numeric' });
</script>

<div class="filters" role="group" aria-label="Report filters">
  <Select label="Time zone" bind:value={tz} options={tzOptions} />
  {#if scrum}
    <Select label="Sprint" bind:value={sprintId} options={reportable.map((s) => ({ value: s.id, label: `${s.name}${s.state === 'active' ? ' (active)' : ''}` }))} disabled={!reportable.length} />
    <Select label="Measure" bind:value={unit} options={[{ value: 'points', label: 'Story points' }, { value: 'count', label: 'Issue count' }]} />
  {/if}
  <Select label="Flow range" bind:value={days} options={[{ value: 14, label: 'Last 14 days' }, { value: 30, label: 'Last 30 days' }, { value: 90, label: 'Last 90 days' }, { value: 180, label: 'Last 180 days' }]} />
</div>

<div class="grid">
  {#if scrum}
    {@const bd = burndown.data}
    <ChartCard
      title="Burndown"
      subtitle={sprint ? `${sprint.name}: remaining ${unit === 'points' ? 'story points' : 'issues'} each day against the ideal line` : 'No started sprint yet'}
      legend={bd ? legendOf(colored(bd.series, BURN)) : []}
      status={sprint ? burndown.status : 'empty'}
      reloading={burndown.reloading}
      errorText={burndown.error}
      emptyText="Start a sprint to see its burndown."
    >
      {#snippet chart()}<TimeChart x={bd.x} series={colored(bd.series, BURN).map((s) => ({ ...s, area: s.id === 'remaining' }))} max={bd.max} unit={unitLabel} label="Burndown of {sprint?.name}" today={sprint?.state === 'active' ? todayIso() : undefined} />{/snippet}
      {#snippet table()}<DataTable caption="Burndown" columns={['Day', 'Remaining', 'Ideal']} rows={bd.x.map((d, i) => [short(d), fmt(bd.series[0].values[i]), fmt(bd.series[1].values[i])])} />{/snippet}
    </ChartCard>

    {@const bu = burnup.data}
    <ChartCard
      title="Burnup"
      subtitle={sprint ? `${sprint.name}: completed work against the sprint's scope` : 'No started sprint yet'}
      legend={bu ? legendOf(colored(bu.series, BURN)) : []}
      status={sprint ? burnup.status : 'empty'}
      reloading={burnup.reloading}
      errorText={burnup.error}
      emptyText="Start a sprint to see its burnup."
    >
      {#snippet chart()}<TimeChart x={bu.x} series={colored(bu.series, BURN)} max={bu.max} unit={unitLabel} label="Burnup of {sprint?.name}" today={sprint?.state === 'active' ? todayIso() : undefined} />{/snippet}
      {#snippet table()}<DataTable caption="Burnup" columns={['Day', 'Scope', 'Completed']} rows={bu.x.map((d, i) => [short(d), fmt(bu.series[0].values[i]), fmt(bu.series[1].values[i])])} />{/snippet}
    </ChartCard>

    {@const ve = velocity.data}
    <ChartCard
      title="Velocity"
      subtitle="Committed and completed work of the last closed sprints"
      legend={ve ? legendOf(colored(ve.series, BURN), 'box') : []}
      status={velocity.status}
      reloading={velocity.reloading}
      errorText={velocity.error}
      emptyText="Complete a sprint to start measuring velocity."
    >
      {#snippet chart()}<BarChart categories={ve.categories} series={colored(ve.series, BURN)} max={ve.max} average={ve.average} unit={unitLabel} label="Velocity" />{/snippet}
      {#snippet table()}<DataTable caption="Velocity" columns={['Sprint', 'Committed', 'Completed']} rows={ve.categories.map((c, i) => [c, fmt(ve.series[0].values[i]), fmt(ve.series[1].values[i])])} />{/snippet}
    </ChartCard>
  {/if}

  <ChartCard
    title="Cumulative flow"
    subtitle="Issues in each column at the end of each day; done at the bottom"
    legend={bands.map((b) => ({ name: b.name, color: b.color, kind: 'box' }))}
    status={cfd.status}
    reloading={cfd.reloading}
    errorText={cfd.error}
  >
    {#snippet chart()}<TimeChart x={cf.x} layers={bands} max={cf.max} unit="issues" label="Cumulative flow" />{/snippet}
    {#snippet table()}<DataTable caption="Cumulative flow" columns={['Day', ...bands.map((b) => b.name)]} rows={cf.x.map((d, i) => [short(d), ...bands.map((b) => fmt(b.values[i]))])} />{/snippet}
  </ChartCard>

  <ChartCard
    title="Cycle time"
    subtitle={cy ? `${cy.points.length} issues · median ${formatHours(cy.raw.cycle_time.p50)} · 85th percentile ${formatHours(cy.raw.cycle_time.p85)}${cy.skipped ? ` · ${cy.skipped} ${cy.skipped === 1 ? 'issue' : 'issues'} skipped In Progress (not plotted)` : ''}` : 'Days from starting work to done, per finished issue'}
    status={cycle.status}
    reloading={cycle.reloading}
    errorText={cycle.error}
    emptyText="No issues finished in this range."
  >
    {#snippet chart()}<TimeChart points={cy.points} lines={cy.lines} max={cy.max} unit="days" label="Cycle time" pointText={(p) => `cycle · ${p.lead} d lead`} />{/snippet}
    {#snippet table()}<DataTable caption="Cycle time" columns={['Finished', 'Cycle time', 'Lead time']} rows={[...cy.raw.issues].sort((a, b) => a.done_at.localeCompare(b.done_at)).map((i) => [short(i.done_at.slice(0, 10)), i.cycle_hours == null ? 'Skipped In Progress' : formatHours(i.cycle_hours), formatHours(i.lead_hours)])} />{/snippet}
  </ChartCard>
</div>

<style>
  .filters {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: var(--space-3);
    margin-bottom: var(--space-4);
  }
  .filters :global(> *) {
    min-width: 180px;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 520px), 1fr));
    gap: var(--space-4);
  }
</style>

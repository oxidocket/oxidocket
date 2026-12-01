// Board report responses as chart-ready data (tested in charts.test.js).
// Series ids are stable so colors follow the entity, never its rank.

/** Burndown: remaining work per day against the ideal line (a reference, not a series). */
export function burndownChart(data) {
  const x = data.points.map((p) => p.date);
  const remaining = data.points.map((p) => p.remaining ?? null);
  const ideal = data.points.map((p) => p.ideal);
  return {
    unit: data.unit,
    x,
    series: [
      { id: 'remaining', name: 'Remaining', values: remaining },
      { id: 'ideal', name: 'Ideal', values: ideal, reference: true },
    ],
    max: Math.max(0, ...remaining.filter((v) => v != null), ...ideal),
  };
}

/** Burnup: scope and completed work per day. */
export function burnupChart(data) {
  const scope = data.points.map((p) => p.scope ?? null);
  const completed = data.points.map((p) => p.completed ?? null);
  return {
    unit: data.unit,
    x: data.points.map((p) => p.date),
    series: [
      { id: 'scope', name: 'Scope', values: scope },
      { id: 'completed', name: 'Completed', values: completed },
    ],
    max: Math.max(0, ...[...scope, ...completed].filter((v) => v != null)),
  };
}

/** Velocity: committed and completed per closed sprint, and the average completed. */
export function velocityChart(data, unit = 'points') {
  const key = unit === 'points' ? 'points' : 'count';
  const committed = data.sprints.map((s) => s[`committed_${key}`] ?? 0);
  const completed = data.sprints.map((s) => s[`completed_${key}`] ?? 0);
  return {
    unit,
    categories: data.sprints.map((s) => s.name),
    series: [
      { id: 'committed', name: 'Committed', values: committed },
      { id: 'completed', name: 'Completed', values: completed },
    ],
    average: data[`average_completed_${key}`] ?? 0,
    max: Math.max(0, ...committed, ...completed),
  };
}

const MAX_BANDS = 8;

/**
 * Cumulative flow: one band per column, the last column (done) at the
 * bottom. Past eight bands the earliest columns fold into "Other" (top).
 */
export function cfdChart(data) {
  const cols = [...data.columns].reverse();
  const kept = cols.length > MAX_BANDS ? cols.slice(0, MAX_BANDS - 1) : cols;
  const rest = cols.slice(kept.length);
  const bands = kept.map((c) => ({ id: c.id, name: c.name, values: c.counts }));
  if (rest.length) bands.push({ id: 'other', name: 'Other', values: data.dates.map((_, i) => rest.reduce((n, c) => n + (c.counts[i] ?? 0), 0)) });
  let base = data.dates.map(() => 0);
  const layers = bands.map((b) => {
    const layer = { ...b, base, top: b.values.map((v, i) => base[i] + (v ?? 0)) };
    base = layer.top;
    return layer;
  });
  return { x: data.dates, layers, max: Math.max(0, ...base) };
}

/** Cycle time: one point per finished issue (days), with the 50th and 85th percentile. */
export function cycleChart(data) {
  const days = (h) => Math.round((h / 24) * 10) / 10;
  const points = data.issues.map((i) => ({ id: i.id, x: i.done_at.slice(0, 10), y: days(i.cycle_hours), lead: days(i.lead_hours) }));
  const p = data.cycle_time ?? {};
  const lines = [
    ['p50', '50%', p.p50],
    ['p85', '85%', p.p85],
  ]
    .filter(([, , v]) => v != null)
    .map(([id, share, v]) => ({ id, label: `${share} within ${formatHours(v)}`, y: days(v) }));
  return { points, lines, max: Math.max(0, ...points.map((pt) => pt.y), ...lines.map((l) => l.y)) };
}

const one = new Intl.NumberFormat('en-US', { maximumFractionDigits: 1 });
/** 5 → "5 h", 36 → "1.5 d" */
export function formatHours(h) {
  if (h == null) return '–';
  return h < 24 ? `${one.format(h)} h` : `${one.format(h / 24)} d`;
}

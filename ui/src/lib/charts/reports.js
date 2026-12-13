// SPDX-License-Identifier: MPL-2.0

// Board report responses as chart-ready data (tested in charts.test.js).
// Series ids are stable so colors follow the entity, never its rank.

/**
 * Day 0 of a sprint that hasn't reached its first day yet (in the viewer's
 * time zone) has no replayed value: it starts at the committed scope.
 */
function withDayZero(points, start, zero) {
  if (!points.length) return start ? [{ date: start, ...zero }] : [];
  return points.map((p, i) => (i === 0 ? { ...zero, ...Object.fromEntries(Object.entries(p).filter(([, v]) => v != null)) } : p));
}

/** Burndown: remaining work per day against the ideal line (a reference, not a series). */
export function burndownChart(data, start = null) {
  const pts = withDayZero(data.points, start, { ideal: data.committed ?? 0, remaining: data.committed ?? 0 });
  const x = pts.map((p) => p.date);
  const remaining = pts.map((p) => p.remaining ?? null);
  const ideal = pts.map((p) => p.ideal);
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
export function burnupChart(data, start = null) {
  const pts = withDayZero(data.points, start, { scope: data.committed ?? 0, completed: 0 });
  const scope = pts.map((p) => p.scope ?? null);
  const completed = pts.map((p) => p.completed ?? null);
  return {
    unit: data.unit,
    x: pts.map((p) => p.date),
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

/**
 * Cycle time: one point per finished issue (days), with the 50th and 85th
 * percentile. Issues never in progress have no cycle time: they are counted
 * (`skipped`), not plotted at zero.
 */
export function cycleChart(data) {
  const days = (h) => Math.round((h / 24) * 10) / 10;
  const points = data.issues.filter((i) => i.cycle_hours != null).map((i) => ({ id: i.id, x: i.done_at.slice(0, 10), y: days(i.cycle_hours), lead: days(i.lead_hours) }));
  const total = data.issue_count ?? data.issues.length;
  const skipped = Math.max(0, total - (data.cycle_time?.count ?? points.length));
  const p = data.cycle_time ?? {};
  const lines = [
    ['p50', '50%', p.p50],
    ['p85', '85%', p.p85],
  ]
    .filter(([, , v]) => v != null)
    .map(([id, share, v]) => ({ id, label: `${share} within ${formatHours(v)}`, y: days(v) }));
  return { points, lines, skipped, max: Math.max(0, ...points.map((pt) => pt.y), ...lines.map((l) => l.y)) };
}

const one = new Intl.NumberFormat('en-US', { maximumFractionDigits: 1 });
/** 5 → "5 h", 36 → "1.5 d" */
export function formatHours(h) {
  if (h == null) return '–';
  return h < 24 ? `${one.format(h)} h` : `${one.format(h / 24)} d`;
}

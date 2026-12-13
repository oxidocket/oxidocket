// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { formatTick, linePath, linear, nearestIndex, niceMax, spreadLabels, ticks } from './scale.js';
import { burndownChart, burnupChart, cfdChart, cycleChart, formatHours, velocityChart } from './reports.js';

describe('scales', () => {
  it('maps linearly and back', () => {
    const s = linear([0, 10], [100, 0]);
    expect(s(5)).toBe(50);
    expect(s.invert(25)).toBe(7.5);
    expect(linear([3, 3], [0, 10])(3)).toBe(0);
  });

  it('rounds the top of an axis up to a clean number with even ticks', () => {
    expect(niceMax(37)).toBe(40);
    expect(niceMax(0)).toBe(1);
    expect(niceMax(1234)).toBe(1500);
    expect(ticks(40, 4)).toEqual([0, 10, 20, 30, 40]);
    // Without a count: as close to four steps as clean steps allow.
    expect(ticks(30)).toEqual([0, 10, 20, 30]);
    expect(ticks(1500)).toEqual([0, 500, 1000, 1500]);
    expect(ticks(40)).toEqual([0, 10, 20, 30, 40]);
    expect(ticks(6)).toEqual([0, 2, 4, 6]);
    expect(ticks(1)).toEqual([0, 0.25, 0.5, 0.75, 1]);
    expect(formatTick(2000)).toBe('2,000');
    expect(formatTick(20000)).toBe('20K');
    expect(formatTick(2.5)).toBe('2.5');
  });

  it('draws lines with gaps where values are missing', () => {
    expect(linePath([[0, 1], [10, 2], [20, null], [30, 4]])).toBe('M0,1L10,2M30,4');
    expect(linePath([])).toBe('');
  });

  it('spreads labels apart, keeping their order', () => {
    expect(spreadLabels([50, 10, 12, 14], 14)).toEqual([52, 10, 24, 38]);
    expect(spreadLabels([0, 100], 14)).toEqual([0, 100]);
  });

  it('finds the nearest x', () => {
    expect(nearestIndex([0, 10, 20], 14)).toBe(1);
    expect(nearestIndex([0, 10, 20], 16)).toBe(2);
    expect(nearestIndex([], 3)).toBe(-1);
  });
});

describe('report charts', () => {
  it('burndown: remaining against the ideal line, stopping at today', () => {
    const c = burndownChart({ unit: 'points', committed: 20, points: [{ date: '2026-11-24', ideal: 20, remaining: 20 }, { date: '2026-11-25', ideal: 10, remaining: 14 }, { date: '2026-11-26', ideal: 0, remaining: null }] });
    expect(c.x).toEqual(['2026-11-24', '2026-11-25', '2026-11-26']);
    expect(c.series.map((s) => [s.id, s.values])).toEqual([
      ['remaining', [20, 14, null]],
      ['ideal', [20, 10, 0]],
    ]);
    expect(c.series[1].reference).toBe(true);
    expect(c.max).toBe(20);
    expect(c.unit).toBe('points');
  });

  it('a sprint starting later today (local time) still shows day 0 at the committed scope', () => {
    const none = burndownChart({ unit: 'points', committed: 20, points: [] }, '2026-12-02');
    expect(none.x).toEqual(['2026-12-02']);
    expect(none.series.map((s) => s.values)).toEqual([[20], [20]]);
    const future = burndownChart({ unit: 'points', committed: 20, points: [{ date: '2026-12-02', ideal: 20, remaining: null }, { date: '2026-12-03', ideal: 10, remaining: null }] });
    expect(future.series[0].values).toEqual([20, null]);
    const up = burnupChart({ unit: 'points', committed: 20, points: [] }, '2026-12-02');
    expect(up.series.map((s) => s.values)).toEqual([[20], [0]]);
  });

  it('burnup: scope and completed', () => {
    const c = burnupChart({ unit: 'count', points: [{ date: '2026-11-24', scope: 5, completed: 0 }, { date: '2026-11-25', scope: 6, completed: 2 }] });
    expect(c.series.map((s) => s.id)).toEqual(['scope', 'completed']);
    expect(c.max).toBe(6);
  });

  it('velocity: committed and completed per closed sprint, with the average', () => {
    const c = velocityChart({ average_completed_points: 12.5, average_completed_count: 4, sprints: [{ name: 'S1', committed_points: 15, completed_points: 10, committed_count: 5, completed_count: 3 }, { name: 'S2', committed_points: 14, completed_points: 15, committed_count: 5, completed_count: 5 }] }, 'points');
    expect(c.categories).toEqual(['S1', 'S2']);
    expect(c.series.map((s) => [s.id, s.values])).toEqual([
      ['committed', [15, 14]],
      ['completed', [10, 15]],
    ]);
    expect(c.average).toBe(12.5);
    expect(velocityChart({ average_completed_count: 4, sprints: [] }, 'count').average).toBe(4);
  });

  it('cfd: columns stacked with done at the bottom, folding past eight bands', () => {
    const cols = Array.from({ length: 10 }, (_, i) => ({ id: `c${i}`, name: `Col ${i}`, counts: [i, i + 1] }));
    const c = cfdChart({ dates: ['2026-11-24', '2026-11-25'], columns: cols });
    expect(c.layers).toHaveLength(8);
    expect(c.layers[0].name).toBe('Col 9');
    expect(c.layers.at(-1)).toMatchObject({ name: 'Other', values: [0 + 1 + 2, 1 + 2 + 3] });
    // Stacked tops: each layer sits on the ones below.
    expect(c.layers[1].base).toEqual(c.layers[0].values);
    expect(c.max).toBe(cols.reduce((n, x) => n + x.counts[1], 0));
  });

  it('cycle time: one point per finished issue, in days, with percentile lines', () => {
    const c = cycleChart({ issues: [{ id: 'a', done_at: '2026-11-20T10:00:00Z', cycle_hours: 48, lead_hours: 72 }], cycle_time: { count: 1, p50: 48, p85: 60, p95: 70 } });
    expect(c.points).toEqual([{ id: 'a', x: '2026-11-20', y: 2, lead: 3 }]);
    expect(c.lines).toEqual([{ id: 'p50', label: '50% within 2 d', y: 2 }, { id: 'p85', label: '85% within 2.5 d', y: 2.5 }]);
    expect(c.skipped).toBe(0);
  });

  it('cycle time: issues that skipped In Progress are counted, not plotted at zero', () => {
    const c = cycleChart({
      issues: [
        { id: 'a', done_at: '2026-11-20T10:00:00Z', cycle_hours: 48, lead_hours: 72 },
        { id: 'b', done_at: '2026-11-21T10:00:00Z', cycle_hours: null, lead_hours: 10 },
      ],
      issue_count: 3,
      cycle_time: { count: 1, p50: 48, p85: 48 },
    });
    expect(c.points.map((p) => p.id)).toEqual(['a']);
    expect(c.skipped).toBe(2);
  });

  it('formats durations', () => {
    expect(formatHours(5)).toBe('5 h');
    expect(formatHours(36)).toBe('1.5 d');
    expect(formatHours(null)).toBe('–');
  });
});

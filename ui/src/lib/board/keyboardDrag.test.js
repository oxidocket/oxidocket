// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { fromView } from './model.js';
import { describeDrop, pickUp, step } from './keyboardDrag.js';

const card = (key, lane = 'all') => ({ id: `id-${key}`, key, summary: key, type_id: 't', status_id: 's', priority: 'medium', assignee_id: lane === 'all' ? null : lane, estimate: 1, parent_id: null, labels: [], rank: key, sprint_id: null });

function model(lanes = [{ id: 'all', label: 'All issues' }]) {
  const cols = [
    { id: 'c1', name: 'To Do', cards: { all: ['A', 'B', 'C'], u1: ['A', 'B'], none: ['C'] } },
    { id: 'c2', name: 'Doing', cards: { all: ['D'], u1: [], none: ['D'] } },
  ];
  return fromView({
    board: { id: 'b', swimlanes: lanes.length > 1 ? 'assignee' : 'none', columns: [] },
    lanes: lanes.map((l) => ({ ...l, count: 0, points: 0 })),
    columns: cols.map((c) => ({
      id: c.id,
      name: c.name,
      status_ids: [],
      count: 0,
      points: 0,
      lanes: lanes.map((l) => ({ lane: l.id, count: c.cards[l.id].length, points: 0, cards: c.cards[l.id].map((k) => card(k, l.id)), next_cursor: null })),
    })),
    total: 4,
    lookups: {},
  });
}

describe('keyboard drag', () => {
  it('picks up a card where it is', () => {
    const s = pickUp(model(), ['id-B']);
    expect(s).toEqual({ ids: ['id-B'], origin: { col: 'c1', lane: 'all', index: 1 }, target: { col: 'c1', lane: 'all', index: 1 } });
  });

  it('moves up and down within a column, staying in bounds', () => {
    const m = model();
    let s = pickUp(m, ['id-B']);
    s = step(m, s, 'up');
    expect(s.target.index).toBe(0);
    expect(step(m, s, 'up').target.index).toBe(0);
    s = step(m, step(m, s, 'down'), 'down');
    // Without B the column holds A and C: the last slot is index 2.
    expect(s.target.index).toBe(2);
    expect(step(m, s, 'down').target.index).toBe(2);
    expect(step(m, s, 'home').target.index).toBe(0);
  });

  it('moves across columns, keeping the position where it can', () => {
    const m = model();
    let s = pickUp(m, ['id-C']);
    s = step(m, s, 'right');
    expect(s.target).toEqual({ col: 'c2', lane: 'all', index: 1 });
    expect(step(m, s, 'right').target.col).toBe('c2');
    expect(step(m, s, 'left').target).toEqual({ col: 'c1', lane: 'all', index: 1 });
  });

  it('skips columns the cards may not move to', () => {
    const m = model();
    const s = pickUp(m, ['id-C']);
    expect(step(m, s, 'right', { allowed: new Set(['c1']) }).target.col).toBe('c1');
    expect(step(m, s, 'right', { allowed: new Set(['c1', 'c2']) }).target.col).toBe('c2');
  });

  it('crosses into the next or previous lane at the edges', () => {
    const m = model([{ id: 'u1', label: 'Ada' }, { id: 'none', label: 'Unassigned' }]);
    let s = pickUp(m, ['id-B']);
    s = step(m, s, 'down');
    expect(s.target).toEqual({ col: 'c1', lane: 'none', index: 0 });
    s = step(m, s, 'up');
    expect(s.target).toEqual({ col: 'c1', lane: 'u1', index: 1 });
  });

  it('describes the drop position for screen readers', () => {
    const m = model([{ id: 'u1', label: 'Ada' }, { id: 'none', label: 'Unassigned' }]);
    const s = step(m, pickUp(m, ['id-A']), 'right');
    expect(describeDrop(m, s)).toBe('Doing, Ada lane, position 1 of 1');
    const single = model();
    expect(describeDrop(single, pickUp(single, ['id-A', 'id-B']))).toBe('To Do, position 1 of 2');
  });
});

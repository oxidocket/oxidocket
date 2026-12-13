// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { fromView } from './model.js';
import { cellKey, placeCard, removeCard } from './model.js';
import { createWipNotices, moveToastText, planUndo, undoSkippedText, undoTargets, wipNoticeText } from './wipNotice.js';

const card = (key) => ({ id: `id-${key}`, key, summary: key, type_id: 't', status_id: 's', priority: 'medium', assignee_id: null, estimate: 1, parent_id: null, labels: [], rank: key, sprint_id: null });

function model() {
  const cols = [
    { id: 'c1', name: 'To Do', cards: ['A', 'B', 'C'] },
    { id: 'c2', name: 'In Progress', cards: ['D'] },
  ];
  return fromView({
    board: { id: 'b', swimlanes: 'none', columns: [] },
    lanes: [{ id: 'all', label: 'All issues', count: 0, points: 0 }],
    columns: cols.map((c) => ({
      id: c.id,
      name: c.name,
      status_ids: [],
      count: c.cards.length,
      points: 0,
      lanes: [{ lane: 'all', count: c.cards.length, points: 0, cards: c.cards.map(card), next_cursor: null }],
    })),
    total: 4,
    lookups: {},
  });
}

/** An in-memory stand-in for sessionStorage. */
function memoryStorage() {
  const data = new Map();
  return { getItem: (k) => data.get(k) ?? null, setItem: (k, v) => data.set(k, String(v)) };
}

const warning = { board_id: 'b', board: 'Flow', column_id: 'c2', column: 'In Progress', max_wip: 6, count: 17, enforce: 'soft', can_override: false };

describe('soft WIP notices', () => {
  it('reads as people talk, from the structured warning', () => {
    expect(wipNoticeText(warning)).toBe('In Progress is over its limit (17/6)');
  });

  it('shows once per column per session', () => {
    const storage = memoryStorage();
    const notices = createWipNotices(storage);
    expect(notices.take(warning)).toBe('In Progress is over its limit (17/6)');
    expect(notices.take({ ...warning, count: 18 })).toBeNull();
    expect(notices.take({ ...warning, column_id: 'c3', column: 'Review' })).toBe('Review is over its limit (17/6)');
    // A reload in the same tab remembers.
    expect(createWipNotices(storage).take(warning)).toBeNull();
    expect(notices.take(null)).toBeNull();
  });

  it('still works when storage is unavailable', () => {
    const broken = {
      getItem: () => {
        throw new Error('denied');
      },
      setItem: () => {
        throw new Error('denied');
      },
    };
    const notices = createWipNotices(broken);
    expect(notices.take(warning)).not.toBeNull();
    expect(notices.take(warning)).toBeNull();
  });

  it('undoes only cards that are still where the move put them', () => {
    const before = model();
    const back = undoTargets(before, ['id-B', 'id-C']);
    // The move: B and C into In Progress.
    let moved = before;
    for (const id of ['id-B', 'id-C']) {
      const card = moved.cells.get(cellKey('c1', 'all')).cards.find((c) => c.id === id);
      moved = placeCard(removeCard(moved, id), card, { col: 'c2', lane: 'all', index: 0 });
    }
    const after = undoTargets(moved, ['id-B', 'id-C']);
    // Meanwhile someone else moves C back to To Do.
    const card = moved.cells.get(cellKey('c2', 'all')).cards.find((c) => c.id === 'id-C');
    const now = placeCard(removeCard(moved, 'id-C'), card, { col: 'c1', lane: 'all', index: 0 });
    const plan = planUndo(now, back, after);
    expect(plan.replay).toEqual([{ ids: ['id-B'], key: 'B', target: { col: 'c1', lane: 'all', index: 1 } }]);
    expect(plan.skipped).toEqual(['C']);
    // Nothing changed meanwhile: everything is undone.
    expect(planUndo(moved, back, after).skipped).toEqual([]);
  });

  it('says which cards Undo left alone', () => {
    expect(undoSkippedText(['UXB-11'])).toBe("UXB-11 was moved by someone else, so it wasn't undone.");
    expect(undoSkippedText(['UXB-11', 'UXB-12'])).toBe("UXB-11, UXB-12 were moved by someone else, so they weren't undone.");
  });

  it('knows where cards came from, for Undo', () => {
    expect(undoTargets(model(), ['id-B', 'id-D', 'id-X'])).toEqual([
      { ids: ['id-B'], key: 'B', target: { col: 'c1', lane: 'all', index: 1 } },
      { ids: ['id-D'], key: 'D', target: { col: 'c2', lane: 'all', index: 0 } },
    ]);
  });
});

describe('move toast', () => {
  it('names what moved, with the limit notice only when there is one', () => {
    expect(moveToastText(['OXI-41'])).toBe('Moved OXI-41');
    expect(moveToastText(['OXI-41', 'OXI-42', 'OXI-43'])).toBe('Moved 3 cards');
    expect(moveToastText(['OXI-41'], 'In Progress is over its limit of 3')).toBe('In Progress is over its limit of 3. Moved OXI-41');
  });
});

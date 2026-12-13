// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import {
  applyEvent,
  applyMoved,
  allowedColumns,
  applyStats,
  appendPage,
  cardFromIssue,
  cellKey,
  cellOf,
  columnForStatus,
  filterModel,
  fromView,
  inScope,
  toModelTarget,
  laneFor,
  neighbours,
  placeCard,
  removeCard,
  wipState,
} from './model.js';

const S = { todo: 's-todo', doing: 's-doing', review: 's-review', done: 's-done' };

function card(key, status, rank, extra = {}) {
  return { id: `id-${key}`, key, summary: key, type_id: 't1', status_id: status, priority: 'medium', assignee_id: null, estimate: 1, parent_id: null, labels: [], rank, sprint_id: null, ...extra };
}

function view({ swimlanes = 'none', cols, lanes = [{ id: 'all', label: 'All issues' }], next = {} } = {}) {
  const columns = cols ?? [
    { id: 'c1', name: 'To Do', status_ids: [S.todo], cards: [card('A-1', S.todo, 'a'), card('A-2', S.todo, 'b')] },
    { id: 'c2', name: 'Doing', status_ids: [S.doing, S.review], max_wip: 2, enforce: 'hard', cards: [card('A-3', S.doing, 'a')] },
    { id: 'c3', name: 'Done', status_ids: [S.done], cards: [] },
  ];
  return {
    board: { id: 'b1', kind: 'kanban', swimlanes, ordering: 'project', version: 1, columns: columns.map(({ cards: _, ...c }) => ({ min_wip: null, max_wip: null, enforce: 'soft', ...c })) },
    sprints: [],
    filter_applied: true,
    total: 3,
    column_limit: 200,
    lanes: lanes.map((l) => ({ count: 0, points: 0, ...l })),
    columns: columns.map((c) => ({
      min_wip: null,
      max_wip: null,
      enforce: 'soft',
      wip: 'ok',
      ...c,
      count: c.count ?? c.cards.length,
      points: c.cards.length,
      next_cursor: next[c.id] ?? null,
      lanes: lanes.map((l) => {
        const cards = c.cards.filter((x) => (c.laneOf ? c.laneOf(x) : 'all') === l.id);
        return { lane: l.id, count: c.count ?? cards.length, points: cards.length, cards, next_cursor: next[c.id] ?? null };
      }),
    })),
    lookups: { users: {}, types: { t1: { name: 'Task' } }, statuses: {}, parents: {} },
  };
}

const keys = (m, col, lane = 'all') => m.cells.get(cellKey(col, lane)).cards.map((c) => c.key);

describe('board model', () => {
  it('splits the view into cells with true counts', () => {
    const m = fromView(view());
    expect(keys(m, 'c1')).toEqual(['A-1', 'A-2']);
    expect(m.cells.get(cellKey('c2', 'all')).count).toBe(1);
    expect(m.columns.map((c) => c.count)).toEqual([2, 1, 0]);
    expect(cellOf(m, 'id-A-2')).toEqual({ col: 'c1', lane: 'all', index: 1 });
    expect(columnForStatus(m, S.review)).toBe('c2');
    expect(columnForStatus(m, 'unknown')).toBeNull();
  });

  it('works out the lane a card belongs in for each swimlane mode', () => {
    const c = card('A-1', S.todo, 'a', { assignee_id: 'u1', parent_id: null, priority: 'high', type_id: 't9' });
    expect(laneFor('none', c)).toBe('all');
    expect(laneFor('assignee', c)).toBe('u1');
    expect(laneFor('parent', c)).toBe('none');
    expect(laneFor('priority', c)).toBe('high');
    expect(laneFor('type', c)).toBe('t9');
  });

  it('places a card at an index, moving counts and recomputing WIP', () => {
    let m = fromView(view());
    m = placeCard(m, m.cells.get(cellKey('c1', 'all')).cards[0], { col: 'c2', lane: 'all', index: 0 });
    expect(keys(m, 'c1')).toEqual(['A-2']);
    expect(keys(m, 'c2')).toEqual(['A-1', 'A-3']);
    expect(m.columns.find((c) => c.id === 'c2')).toMatchObject({ count: 2, wip: 'at_limit' });
    expect(m.columns.find((c) => c.id === 'c1').count).toBe(1);
  });

  it('places by rank when no index is given, and only inside the loaded window', () => {
    let m = fromView(view({ next: { c1: 'cursor' }, cols: [{ id: 'c1', name: 'To Do', status_ids: [S.todo], count: 50, cards: [card('A-1', S.todo, 'a'), card('A-2', S.todo, 'c')] }, { id: 'c2', name: 'Doing', status_ids: [S.doing], cards: [card('A-3', S.doing, 'b')] }] }));
    // Rank "b" falls inside the loaded window of c1: inserted in order.
    m = placeCard(m, m.cells.get(cellKey('c2', 'all')).cards[0], { col: 'c1', lane: 'all' });
    expect(keys(m, 'c1')).toEqual(['A-1', 'A-3', 'A-2']);
    expect(m.cells.get(cellKey('c1', 'all')).count).toBe(51);
    // Rank "z" falls beyond the loaded cards while more exist: counted, not shown.
    m = placeCard(m, card('A-9', S.todo, 'z'), { col: 'c1', lane: 'all' });
    expect(keys(m, 'c1')).toEqual(['A-1', 'A-3', 'A-2']);
    expect(m.cells.get(cellKey('c1', 'all')).count).toBe(52);
    expect(m.columns.find((c) => c.id === 'c1').count).toBe(52);
  });

  it('puts unranked cards after ranked ones', () => {
    let m = fromView(view());
    m = placeCard(m, card('A-8', S.todo, null), { col: 'c1', lane: 'all' });
    m = placeCard(m, card('A-7', S.todo, 'a0'), { col: 'c1', lane: 'all' });
    expect(keys(m, 'c1')).toEqual(['A-1', 'A-7', 'A-2', 'A-8']);
  });

  it('can show a card without counting it (its count is already in the totals)', () => {
    const m = placeCard(fromView(view()), card('A-9', S.todo, 'a5'), { col: 'c1', lane: 'all' }, { count: false });
    expect(keys(m, 'c1')).toEqual(['A-1', 'A-9', 'A-2']);
    expect(m.cells.get(cellKey('c1', 'all')).count).toBe(2);
    expect(m.columns[0].count).toBe(2);
    expect(m.total).toBe(3);
  });

  it('takes true counts and WIP from a fresh view', () => {
    const fresh = view({ cols: [{ id: 'c1', name: 'To Do', status_ids: [S.todo], count: 40, cards: [] }, { id: 'c2', name: 'Doing', status_ids: [S.doing], max_wip: 2, enforce: 'hard', count: 1, cards: [] }, { id: 'c3', name: 'Done', status_ids: [S.done], count: 7, cards: [] }] });
    fresh.columns[0].wip = 'ok';
    fresh.total = 48;
    const m = applyStats(fromView(view()), fresh);
    expect(m.columns.map((c) => c.count)).toEqual([40, 1, 7]);
    expect(m.cells.get(cellKey('c1', 'all')).count).toBe(40);
    expect(keys(m, 'c1')).toEqual(['A-1', 'A-2']);
    expect(m.total).toBe(48);
  });

  it('removes a card and adjusts counts', () => {
    let m = removeCard(fromView(view()), 'id-A-3');
    expect(keys(m, 'c2')).toEqual([]);
    expect(m.columns.find((c) => c.id === 'c2').count).toBe(0);
    expect(m.total).toBe(2);
    expect(removeCard(m, 'nope')).toBe(m);
  });

  it('names the neighbours for a drop, skipping the cards being moved', () => {
    const m = fromView(view());
    expect(neighbours(m, { col: 'c1', lane: 'all', index: 1 }, [])).toEqual({ before: 'A-2', after: 'A-1' });
    expect(neighbours(m, { col: 'c1', lane: 'all', index: 2 }, [])).toEqual({ before: null, after: 'A-2' });
    expect(neighbours(m, { col: 'c1', lane: 'all', index: 0 }, ['id-A-1'])).toEqual({ before: 'A-2', after: null });
    expect(neighbours(m, { col: 'c3', lane: 'all', index: 0 }, [])).toEqual({ before: null, after: null });
  });

  it('computes WIP state like the server', () => {
    expect(wipState({ count: 3, max_wip: 2 })).toBe('over');
    expect(wipState({ count: 2, max_wip: 2 })).toBe('at_limit');
    expect(wipState({ count: 1, min_wip: 2, max_wip: 5 })).toBe('under');
    expect(wipState({ count: 1 })).toBe('ok');
  });

  it("takes the server's word after a move: card, column and lane stats", () => {
    let m = fromView(view());
    m = placeCard(m, m.cells.get(cellKey('c1', 'all')).cards[0], { col: 'c2', lane: 'all', index: 0 });
    m = applyMoved(m, {
      card: card('A-1', S.doing, '0'),
      to_column: 'c2',
      columns: [{ id: 'c2', count: 7, points: 9, wip: 'over', max_wip: 2, enforce: 'hard' }],
      lanes: [{ column_id: 'c2', lane: 'all', count: 7, points: 9 }],
    });
    expect(keys(m, 'c2')).toEqual(['A-1', 'A-3']);
    expect(m.cells.get(cellKey('c2', 'all')).cards[0]).toMatchObject({ status_id: S.doing, rank: '0' });
    expect(m.columns.find((c) => c.id === 'c2')).toMatchObject({ count: 7, wip: 'over' });
    expect(m.cells.get(cellKey('c2', 'all')).count).toBe(7);
  });

  it('appends a page of cards and its lookups', () => {
    let m = fromView(view({ next: { c1: 'cur' } }));
    m = appendPage(m, 'c1', 'all', { items: [card('A-5', S.todo, 'x')], next_cursor: null, lookups: { users: { u9: { id: 'u9' } } } });
    expect(keys(m, 'c1')).toEqual(['A-1', 'A-2', 'A-5']);
    expect(m.cells.get(cellKey('c1', 'all')).next).toBeNull();
    expect(m.lookups.users.u9).toEqual({ id: 'u9' });
    expect(m.lookups.types.t1).toBeTruthy();
  });

  it('turns an issue from the issues API into a card', () => {
    const issue = { id: 'i', key: 'A-1', summary: 's', type: { id: 't' }, status: { id: S.todo }, priority: 'high', assignee: { id: 'u' }, estimate: 3, parent: { id: 'p', key: 'A-0' }, labels: ['x'], rank: 'r' };
    expect(cardFromIssue(issue)).toEqual({ id: 'i', key: 'A-1', summary: 's', type_id: 't', status_id: S.todo, priority: 'high', assignee_id: 'u', estimate: 3, parent_id: 'p', labels: ['x'], rank: 'r', sprint_id: null });
  });
});

describe('live events', () => {
  const moved = (over) => ({ kind: 'board.card_moved', data: { board_id: 'b1', actor_id: 'u2', id: 'id-A-1', key: 'A-1', fields: ['status'], status_id: S.doing, assignee_id: null, priority: 'medium', parent_id: null, type_id: 't1', from_column: 'c1', to_column: 'c2', lane: 'all', rank: 'b', rank_scope: 'project', ...over } });

  it("follows another person's move on this board", () => {
    const { model, fetch } = applyEvent(fromView(view()), moved());
    expect(keys(model, 'c1')).toEqual(['A-2']);
    expect(keys(model, 'c2')).toEqual(['A-3', 'A-1']);
    expect(model.cells.get(cellKey('c2', 'all')).cards[1]).toMatchObject({ status_id: S.doing, rank: 'b' });
    expect(fetch).toEqual([]);
  });

  it("places another board's move by status, and fetches cards it doesn't know", () => {
    let r = applyEvent(fromView(view()), moved({ board_id: 'other', to_column: 'x9', status_id: S.done, rank: null }));
    expect(keys(r.model, 'c3')).toEqual(['A-1']);
    expect(r.reconcile).toBe(false);
    r = applyEvent(r.model, moved({ id: 'id-NEW', key: 'A-77', status_id: S.todo }));
    expect(r.fetch).toEqual(['A-77']);
  });

  it("leaves counts to the server for cards it doesn't hold (they may be counted beyond the loaded window)", () => {
    const m = fromView(view());
    const moves = applyEvent(m, moved({ id: 'id-NEW', key: 'A-77', from_column: 'c1', to_column: 'c2' }));
    expect(moves.model.columns.map((c) => c.count)).toEqual([2, 1, 0]);
    expect(moves.reconcile).toBe(true);
    expect(applyEvent(m, { kind: 'issue.updated', data: { id: 'id-ZZ', key: 'A-99', fields: ['status'] } }).reconcile).toBe(true);
    expect(applyEvent(m, { kind: 'issue.deleted', data: { id: 'id-ZZ', key: 'A-99' } }).reconcile).toBe(true);
    expect(applyEvent(m, { kind: 'issue.updated', data: { id: 'id-A-2', key: 'A-2', fields: ['summary'] } }).reconcile).toBe(false);
  });

  it('drops a card moved to a status the board does not show', () => {
    const { model } = applyEvent(fromView(view()), moved({ board_id: 'other', status_id: 's-hidden' }));
    expect(cellOf(model, 'id-A-1')).toBeNull();
    expect(model.columns[0].count).toBe(1);
  });

  const boardOrdered = () => {
    const m = fromView(view());
    return { ...m, board: { ...m.board, ordering: 'board' } };
  };

  it('reorders cards on board.reranked for a board-ordered board', () => {
    const { model } = applyEvent(boardOrdered(), { kind: 'board.reranked', data: { board_id: 'b1', ranks: [{ id: 'id-A-1', rank: 'c' }] } });
    expect(keys(model, 'c1')).toEqual(['A-2', 'A-1']);
    expect(applyEvent(boardOrdered(), { kind: 'board.reranked', data: { board_id: 'other', ranks: [{ id: 'id-A-1', rank: 'c' }] } }).model).toEqual(boardOrdered());
  });

  it('reorders cards on issues.reranked for a project-ordered board only', () => {
    const ev = { kind: 'issues.reranked', data: { ranks: [{ id: 'id-A-1', rank: 'c' }] } };
    expect(keys(applyEvent(fromView(view()), ev).model, 'c1')).toEqual(['A-2', 'A-1']);
    expect(keys(applyEvent(boardOrdered(), ev).model, 'c1')).toEqual(['A-1', 'A-2']);
  });

  it('reloads when a rerank was too large to list', () => {
    expect(applyEvent(boardOrdered(), { kind: 'board.reranked', data: null }).reload).toBe(true);
    expect(applyEvent(fromView(view()), { kind: 'issues.reranked', data: { ranks: null } }).reload).toBe(true);
  });

  it("only takes another board's rank when both use project ordering", () => {
    const ev = moved({ board_id: 'other', to_column: 'x', status_id: S.todo, rank: 'c', rank_scope: 'board' });
    expect(keys(applyEvent(fromView(view()), ev).model, 'c1')).toEqual(['A-1', 'A-2']);
    expect(keys(applyEvent(fromView(view()), { ...ev, data: { ...ev.data, rank_scope: 'project' } }).model, 'c1')).toEqual(['A-2', 'A-1']);
  });

  it('refetches cards whose shown fields changed, removes deleted ones, fetches new ones', () => {
    const m = fromView(view());
    expect(applyEvent(m, { kind: 'issue.updated', data: { id: 'id-A-2', key: 'A-2', fields: ['summary'] } }).fetch).toEqual(['A-2']);
    expect(applyEvent(m, { kind: 'issue.updated', data: { id: 'id-A-2', key: 'A-2', fields: ['description'] } }).fetch).toEqual([]);
    expect(applyEvent(m, { kind: 'issue.updated', data: { id: 'id-ZZ', key: 'A-99', fields: ['status'] } }).fetch).toEqual(['A-99']);
    expect(applyEvent(m, { kind: 'issue.created', data: { id: 'id-N', key: 'A-50' } }).fetch).toEqual(['A-50']);
    const del = applyEvent(m, { kind: 'issue.deleted', data: { id: 'id-A-2', key: 'A-2' } });
    expect(keys(del.model, 'c1')).toEqual(['A-1']);
  });

  it('asks for a reload when the board itself changed', () => {
    expect(applyEvent(fromView(view()), { kind: 'board.updated', data: { id: 'b1', fields: ['columns'] } }).reload).toBe(true);
    expect(applyEvent(fromView(view()), { kind: 'board.updated', data: { id: 'other' } }).reload).toBe(false);
    expect(applyEvent(fromView(view()), { kind: 'sprint.started', data: { board_id: 'b1' } }).reload).toBe(true);
  });
});

describe('swimlanes', () => {
  it('moves a card between lanes when its assignee changes', () => {
    const lanes = [{ id: 'u1', label: 'Ada' }, { id: 'none', label: 'Unassigned' }];
    const laneOf = (c) => c.assignee_id ?? 'none';
    const v = view({
      swimlanes: 'assignee',
      lanes,
      cols: [{ id: 'c1', name: 'To Do', status_ids: [S.todo], laneOf, cards: [card('A-1', S.todo, 'a', { assignee_id: 'u1' }), card('A-2', S.todo, 'b')] }],
    });
    const m = fromView(v);
    expect(keys(m, 'c1', 'u1')).toEqual(['A-1']);
    const { model } = applyEvent(m, { kind: 'board.card_moved', data: { board_id: 'b1', id: 'id-A-1', key: 'A-1', status_id: S.todo, assignee_id: null, to_column: 'c1', lane: 'none', rank: 'c', fields: ['assignee'] } });
    expect(keys(model, 'c1', 'u1')).toEqual([]);
    expect(keys(model, 'c1', 'none')).toEqual(['A-2', 'A-1']);
    expect(model.lanes.find((l) => l.id === 'u1').count).toBe(0);
  });
});

describe('workflow', () => {
  it('allows the columns showing a status every moving card may move to', () => {
    const m = fromView(view());
    // From To Do only Doing is allowed; from Doing only Done.
    const targets = (from) => ({ [S.todo]: [S.todo, S.doing], [S.doing]: [S.doing, S.done] })[from] ?? [];
    const a1 = m.cells.get(cellKey('c1', 'all')).cards[0];
    const a3 = m.cells.get(cellKey('c2', 'all')).cards[0];
    expect([...allowedColumns(m, [a1], targets)].sort()).toEqual(['c1', 'c2']);
    expect([...allowedColumns(m, [a1, a3], targets)].sort()).toEqual(['c2']);
    expect(allowedColumns(m, [a1], null)).toBeNull();
  });
});

describe('filtered display', () => {
  it('keeps only matching cards, leaving counts as they are', () => {
    const m = fromView(view());
    const shown = filterModel(m, (c) => c.key !== 'A-1');
    expect(keys(shown, 'c1')).toEqual(['A-2']);
    expect(shown.cells.get(cellKey('c1', 'all')).count).toBe(2);
    expect(filterModel(m, null)).toBe(m);
  });

  it('turns a drop slot among the shown cards into a position among all cards', () => {
    let m = fromView(view());
    m = placeCard(m, card('A-5', S.todo, 'c'), { col: 'c1', lane: 'all' });
    // All: A-1 A-2 A-5; shown: A-1 A-5 (A-2 hidden by a quick filter).
    const shown = filterModel(m, (c) => c.key !== 'A-2');
    const t = (index, moving = []) => toModelTarget(m, shown, { col: 'c1', lane: 'all', index }, moving).index;
    expect(t(0)).toBe(0);
    expect(t(1)).toBe(2); // before A-5
    expect(t(2)).toBe(3); // after A-5, the last shown
    expect(t(1, ['id-A-1'])).toBe(2); // without A-1: A-2 A-5; after A-5
    expect(toModelTarget(m, shown, { col: 'c3', lane: 'all', index: 0 }, []).index).toBe(0);
  });
});

describe('board scope', () => {
  const c = (extra) => card('A-1', S.todo, 'a', extra);

  it('applies the board filter like the server', () => {
    expect(inScope({ board: { filter: null }, sprints: [] }, c())).toBe(true);
    const f = (filter) => ({ board: { kind: 'kanban', filter }, sprints: [] });
    expect(inScope(f({ type_ids: ['t1'] }), c())).toBe(true);
    expect(inScope(f({ type_ids: ['t2'] }), c())).toBe(false);
    expect(inScope(f({ labels: ['ui', 'api'] }), c({ labels: ['api'] }))).toBe(true);
    expect(inScope(f({ labels: ['ui'] }), c({ labels: ['api'] }))).toBe(false);
    expect(inScope(f({ assignee_ids: ['u1'] }), c({ assignee_id: 'u1' }))).toBe(true);
    expect(inScope(f({ assignee_ids: ['u1'] }), c())).toBe(false);
    expect(inScope(f({ assignee_ids: ['u1'], unassigned: true }), c())).toBe(true);
    expect(inScope(f({ unassigned: true }), c({ assignee_id: 'u1' }))).toBe(false);
    expect(inScope(f({ priorities: ['high'] }), c())).toBe(false);
    expect(inScope(f({ parent_ids: ['p'] }), c({ parent_id: 'p' }))).toBe(true);
  });

  it('shows only cards of the shown sprints on a scrum board', () => {
    const m = { board: { kind: 'scrum', filter: null }, sprints: [{ id: 'sp1' }] };
    expect(inScope(m, c({ sprint_id: 'sp1' }))).toBe(true);
    expect(inScope(m, c({ sprint_id: null }))).toBe(false);
  });

  it('cannot judge an OQL scope locally', () => {
    expect(inScope({ board: { kind: 'kanban', filter_oql: 'x', filter: null }, filterApplied: true, sprints: [] }, c())).toBeNull();
    // Saved but not evaluated (no search engine): the board shows everything.
    expect(inScope({ board: { kind: 'kanban', filter_oql: 'x', filter: null }, filterApplied: false, sprints: [] }, c())).toBe(true);
  });
});

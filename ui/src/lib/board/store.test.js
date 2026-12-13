// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it, vi } from 'vitest';
import { createBoardStore } from './store.js';
import { cellKey } from './model.js';

const S = { todo: 's-todo', doing: 's-doing', done: 's-done' };
const card = (key, status, rank, extra = {}) => ({ id: `id-${key}`, key, summary: key, type_id: 't1', status_id: status, priority: 'medium', assignee_id: null, estimate: 1, parent_id: null, labels: [], rank, sprint_id: null, ...extra });

function viewOf(cols, { kind = 'kanban', sprints = [], next = {} } = {}) {
  return {
    board: { id: 'b1', kind, swimlanes: 'none', ordering: 'project', version: 1, filter: null, columns: cols.map(({ cards: _, ...c }) => ({ min_wip: null, max_wip: null, enforce: 'soft', ...c })) },
    sprints,
    filter_applied: true,
    total: cols.reduce((n, c) => n + c.cards.length, 0),
    column_limit: 200,
    lanes: [{ id: 'all', label: 'All issues', count: 0, points: 0 }],
    columns: cols.map((c) => ({ min_wip: null, max_wip: null, enforce: 'soft', wip: 'ok', ...c, count: c.cards.length, points: c.cards.length, next_cursor: next[c.id] ?? null, lanes: [{ lane: 'all', count: c.cards.length, points: c.cards.length, cards: c.cards, next_cursor: next[c.id] ?? null }] })),
    lookups: { users: {}, types: {}, statuses: {}, parents: {} },
  };
}

const VIEW = () =>
  viewOf([
    { id: 'c1', name: 'To Do', status_ids: [S.todo], cards: [card('A-1', S.todo, 'a'), card('A-2', S.todo, 'b'), card('A-3', S.todo, 'c')] },
    { id: 'c2', name: 'Doing', status_ids: [S.doing], max_wip: 1, enforce: 'hard', cards: [card('A-4', S.doing, 'a')] },
    { id: 'c3', name: 'Done', status_ids: [S.done], cards: [] },
  ]);

function apiError(status, problem) {
  return Object.assign(new Error(problem.detail ?? problem.title ?? 'error'), { status, problem, fieldErrors: problem.errors ?? null });
}

/** A fake API: `routes` maps "METHOD path" (path without query) to a handler. */
function fakeApi(routes) {
  const calls = [];
  const call = async (method, path, body, opts) => {
    calls.push({ method, path, body, opts });
    const bare = path.split('?')[0];
    const h = routes[`${method} ${bare}`];
    if (!h) throw new Error(`unexpected ${method} ${path}`);
    return h({ path, body, opts, calls });
  };
  return {
    calls,
    get: (p, o) => call('GET', p, undefined, o),
    post: (p, b, o) => call('POST', p, b, o),
  };
}

const deferred = () => {
  let resolve, reject;
  const promise = new Promise((a, b) => ((resolve = a), (reject = b)));
  return { promise, resolve, reject };
};

function setup(routes = {}, view = VIEW()) {
  let snap;
  const api = fakeApi({ 'GET /boards/b1/view': () => ({ data: view, etag: 'W/"1"' }), ...routes });
  const store = createBoardStore({ api, boardId: 'b1', onChange: (s) => (snap = s) });
  return { api, store, snap: () => snap };
}

const keys = (snap, col) => snap.model.cells.get(cellKey(col, 'all')).cards.map((c) => c.key);
const movedOk = (key, status, col, rank) => ({ card: card(key, status, rank), to_column: col, columns: [], lanes: [], wip_overridden: false });

describe('board store: loading', () => {
  it('loads the view, then revalidates with its ETag', async () => {
    const { api, store, snap } = setup();
    await store.load();
    expect(snap().status).toBe('ready');
    expect(keys(snap(), 'c1')).toEqual(['A-1', 'A-2', 'A-3']);
    api.get = vi.fn(async () => ({ data: null, notModified: true, etag: 'W/"1"' }));
    const before = snap().model;
    await store.load();
    expect(api.get.mock.calls[0][1].headers['If-None-Match']).toBe('W/"1"');
    expect(snap().model).toBe(before);
  });

  it('shows a cached view at once on return, then revalidates it (304 keeps it)', async () => {
    const cache = new Map();
    let snap;
    const api = fakeApi({ 'GET /boards/b1/view': () => ({ data: VIEW(), etag: 'W/"1"' }) });
    const a = createBoardStore({ api, boardId: 'b1', cache, onChange: (s) => (snap = s) });
    await a.load();
    a.destroy();
    const api2 = { get: vi.fn(async () => ({ data: null, notModified: true, etag: 'W/"1"' })) };
    const b = createBoardStore({ api: api2, boardId: 'b1', cache, onChange: (s) => (snap = s) });
    expect(b.snapshot.status).toBe('ready');
    expect(b.snapshot.model.cells.get(cellKey('c1', 'all')).cards).toHaveLength(3);
    await b.load();
    expect(api2.get.mock.calls[0][1].headers['If-None-Match']).toBe('W/"1"');
    expect(snap.status).toBe('ready');
  });

  it('reports a missing board and a broken OQL scope', async () => {
    const missing = setup({ 'GET /boards/b1/view': () => Promise.reject(apiError(404, { title: 'Not Found' })) });
    await missing.store.load();
    expect(missing.snap().status).toBe('missing');
    const oql = setup({ 'GET /boards/b1/view': () => Promise.reject(apiError(422, { title: 'x', errors: { filter_oql: ['unknown field "foo"'] } })) });
    await oql.store.load();
    expect(oql.snap()).toMatchObject({ status: 'invalid', error: expect.objectContaining({ status: 422 }) });
  });

  it('loads more cards of a column', async () => {
    const view = viewOf([{ id: 'c1', name: 'To Do', status_ids: [S.todo], cards: [card('A-1', S.todo, 'a')] }], { next: { c1: 'cur1' } });
    const { api, store, snap } = setup({ 'GET /boards/b1/columns/c1/cards': () => ({ items: [card('A-9', S.todo, 'z')], next_cursor: null, lookups: {} }) }, view);
    await store.load();
    await store.loadMore('c1', 'all');
    expect(keys(snap(), 'c1')).toEqual(['A-1', 'A-9']);
    expect(api.calls.at(-1).path).toBe('/boards/b1/columns/c1/cards?cursor=cur1');
  });
});

describe('board store: moves', () => {
  it('moves optimistically, then takes the server answer', async () => {
    const d = deferred();
    const { api, store, snap } = setup({ 'POST /boards/b1/move': () => d.promise });
    await store.load();
    const done = store.move(['id-A-2'], { col: 'c3', lane: 'all', index: 0 });
    expect(keys(snap(), 'c3')).toEqual(['A-2']);
    expect(keys(snap(), 'c1')).toEqual(['A-1', 'A-3']);
    expect(api.calls.at(-1).body).toEqual({ issue: 'A-2', to_column: 'c3' });
    d.resolve({ ...movedOk('A-2', S.done, 'c3', 'm'), columns: [{ id: 'c3', count: 1, points: 1, wip: 'ok', enforce: 'soft' }] });
    const r = await done;
    expect(r).toMatchObject({ ok: true, moved: ['A-2'] });
    expect(snap().model.cells.get(cellKey('c3', 'all')).cards[0]).toMatchObject({ status_id: S.done, rank: 'm' });
  });

  it('names a neighbour so the card lands where it was dropped', async () => {
    const { api, store } = setup({ 'POST /boards/b1/move': ({ body }) => movedOk(body.issue, S.doing, 'c2', 'b') });
    await store.load();
    await store.move(['id-A-1'], { col: 'c2', lane: 'all', index: 1 });
    expect(api.calls.at(-1).body).toEqual({ issue: 'A-1', to_column: 'c2', after: 'A-4' });
    await store.move(['id-A-3'], { col: 'c2', lane: 'all', index: 0 });
    expect(api.calls.at(-1).body).toEqual({ issue: 'A-3', to_column: 'c2', before: 'A-4' });
  });

  it('rolls back a refused move and says why', async () => {
    const { store, snap } = setup({ 'POST /boards/b1/move': () => Promise.reject(apiError(422, { title: 'x', errors: { to_column: ['the workflow does not allow moving A-2 from To Do to any status of Done'] } })) });
    await store.load();
    const r = await store.move(['id-A-2'], { col: 'c3', lane: 'all', index: 0 });
    expect(keys(snap(), 'c1')).toEqual(['A-1', 'A-2', 'A-3']);
    expect(keys(snap(), 'c3')).toEqual([]);
    expect(r).toMatchObject({ ok: false, moved: [], failed: ['A-2'], message: expect.stringContaining('workflow does not allow') });
  });

  it('stops at a hard WIP limit and can retry with an override', async () => {
    const wip = { board: 'Team', board_id: 'b1', column: 'Doing', column_id: 'c2', count: 1, max_wip: 1, enforce: 'hard', can_override: true };
    const route = vi.fn(({ body }) => (body.override ? movedOk(body.issue, S.doing, 'c2', 'b') : Promise.reject(apiError(409, { type: 'wip_limit', title: 'Conflict', detail: 'full', wip }))));
    const { api, store, snap } = setup({ 'POST /boards/b1/move': route });
    await store.load();
    const r = await store.move(['id-A-1'], { col: 'c2', lane: 'all', index: 1 });
    expect(r).toMatchObject({ ok: false, wip });
    expect(keys(snap(), 'c2')).toEqual(['A-4']);
    const again = await store.move(['id-A-1'], { col: 'c2', lane: 'all', index: 1 }, { override: true });
    expect(again.ok).toBe(true);
    expect(api.calls.at(-1).body).toMatchObject({ issue: 'A-1', override: true });
    expect(keys(snap(), 'c2')).toEqual(['A-4', 'A-1']);
  });

  it('moves several cards in order, keeping the ones that succeeded', async () => {
    const route = vi.fn(({ body }) => (body.issue === 'A-3' ? Promise.reject(apiError(422, { title: 'x', errors: { to_column: ['not allowed'] } })) : movedOk(body.issue, S.done, 'c3', body.issue === 'A-1' ? 'a' : 'b')));
    const { api, store, snap } = setup({ 'POST /boards/b1/move': route });
    await store.load();
    const r = await store.move(['id-A-1', 'id-A-2', 'id-A-3'], { col: 'c3', lane: 'all', index: 0 });
    const bodies = api.calls.filter((c) => c.method === 'POST').map((c) => c.body);
    expect(bodies).toEqual([
      { issue: 'A-1', to_column: 'c3' },
      { issue: 'A-2', to_column: 'c3', after: 'A-1' },
      { issue: 'A-3', to_column: 'c3', after: 'A-2' },
    ]);
    expect(r).toMatchObject({ ok: false, moved: ['A-1', 'A-2'], failed: ['A-3'] });
    expect(keys(snap(), 'c3')).toEqual(['A-1', 'A-2']);
    expect(keys(snap(), 'c1')).toEqual(['A-3']);
  });

  it('reorders within a cell in one atomic rank call', async () => {
    const { api, store, snap } = setup({ 'POST /boards/b1/rank': () => [{ id: 'id-A-3', rank: '0' }, { id: 'id-A-2', rank: '1' }] });
    await store.load();
    const r = await store.move(['id-A-3', 'id-A-2'], { col: 'c1', lane: 'all', index: 0 });
    expect(api.calls.at(-1).body).toEqual({ issues: ['A-3', 'A-2'], before: 'A-1' });
    expect(r.ok).toBe(true);
    expect(keys(snap(), 'c1')).toEqual(['A-3', 'A-2', 'A-1']);
  });

  it('does nothing for a drop where the cards already are', async () => {
    const { api, store } = setup();
    await store.load();
    const r = await store.move(['id-A-2'], { col: 'c1', lane: 'all', index: 1 });
    expect(r).toMatchObject({ ok: true, moved: [] });
    expect(api.calls.filter((c) => c.method === 'POST')).toEqual([]);
  });
});

describe('board store: live events', () => {
  const remoteMove = { kind: 'board.card_moved', data: { board_id: 'b1', actor_id: 'u2', id: 'id-A-1', key: 'A-1', fields: ['status'], status_id: S.done, to_column: 'c3', from_column: 'c1', lane: 'all', rank: 'q', rank_scope: 'project', type_id: 't1', priority: 'medium' } };

  it('applies remote moves and marks the card as changed by someone else', async () => {
    const { store, snap } = setup();
    await store.load();
    store.handle(remoteMove);
    expect(keys(snap(), 'c3')).toEqual(['A-1']);
    expect(snap().flash.has('id-A-1')).toBe(true);
  });

  it('holds events during a drag and applies them on drop', async () => {
    const { store, snap } = setup();
    await store.load();
    store.hold();
    store.handle(remoteMove);
    expect(keys(snap(), 'c3')).toEqual([]);
    store.release();
    expect(keys(snap(), 'c3')).toEqual(['A-1']);
  });

  it("defers events about a card while its own move is in flight", async () => {
    const d = deferred();
    const { store, snap } = setup({ 'POST /boards/b1/move': () => d.promise });
    await store.load();
    const done = store.move(['id-A-1'], { col: 'c2', lane: 'all', index: 1 });
    // Our own move's event arrives before the response: no jump back and forth.
    store.handle({ ...remoteMove, data: { ...remoteMove.data, status_id: S.doing, to_column: 'c2', rank: 'b' } });
    expect(keys(snap(), 'c2')).toEqual(['A-4', 'A-1']);
    d.resolve(movedOk('A-1', S.doing, 'c2', 'b'));
    await done;
    expect(keys(snap(), 'c2')).toEqual(['A-4', 'A-1']);
    expect(snap().flash.has('id-A-1')).toBe(false);
  });

  it('refetches a card whose fields changed, moving it if its status changed', async () => {
    let status = S.todo;
    const { store, snap } = setup({
      'GET /issues/A-2': () => ({ id: 'id-A-2', key: 'A-2', summary: 'Renamed', type: { id: 't1' }, status: { id: status }, priority: 'medium', labels: [], rank: 'b' }),
    });
    await store.load();
    store.handle({ kind: 'issue.updated', data: { id: 'id-A-2', key: 'A-2', fields: ['summary'] } });
    await store.settled();
    expect(snap().model.cells.get(cellKey('c1', 'all')).cards[1].summary).toBe('Renamed');
    status = S.done;
    store.handle({ kind: 'issue.updated', data: { id: 'id-A-2', key: 'A-2', fields: ['status'] } });
    await store.settled();
    expect(keys(snap(), 'c1')).toEqual(['A-1', 'A-3']);
    expect(keys(snap(), 'c3')).toEqual(['A-2']);
  });

  it('drops a card that left the board filter, or was deleted meanwhile', async () => {
    const view = VIEW();
    view.board.filter = { labels: ['ui'] };
    const { store, snap } = setup(
      {
        'GET /issues/A-1': () => ({ id: 'id-A-1', key: 'A-1', summary: 'A-1', type: { id: 't1' }, status: { id: S.todo }, priority: 'medium', labels: ['api'], rank: 'a' }),
        'GET /issues/A-2': () => Promise.reject(apiError(404, { title: 'Not Found' })),
      },
      view,
    );
    await store.load();
    store.handle({ kind: 'issue.updated', data: { id: 'id-A-1', key: 'A-1', fields: ['labels'] } });
    store.handle({ kind: 'issue.updated', data: { id: 'id-A-2', key: 'A-2', fields: ['summary'] } });
    await store.settled();
    expect(keys(snap(), 'c1')).toEqual(['A-3']);
  });

  it("shows a card it didn't hold without counting it twice, then takes the server's counts", async () => {
    vi.useFakeTimers();
    try {
      const fresh = VIEW();
      fresh.columns[0].count = 41;
      fresh.columns[0].lanes[0].count = 41;
      fresh.total = 42;
      const { api, store, snap } = setup({
        'GET /issues/A-99': () => ({ id: 'id-A-99', key: 'A-99', summary: 'x', type: { id: 't1' }, status: { id: S.todo }, priority: 'medium', labels: [], rank: 'bb' }),
      });
      await store.load();
      api.get = vi.fn(async (path, opts) => (path.startsWith('/issues/') ? { id: 'id-A-99', key: 'A-99', summary: 'x', type: { id: 't1' }, status: { id: S.todo }, priority: 'medium', labels: [], rank: 'bb' } : path.includes('limit=1') ? fresh : { data: VIEW(), etag: 'W/"1"' }));
      store.handle({ kind: 'issue.updated', data: { id: 'id-A-99', key: 'A-99', fields: ['status'] } });
      await vi.advanceTimersByTimeAsync(10);
      expect(keys(snap(), 'c1')).toEqual(['A-1', 'A-2', 'A-99', 'A-3']);
      expect(snap().model.columns[0].count).toBe(3);
      await vi.advanceTimersByTimeAsync(1500);
      expect(api.get.mock.calls.some(([p]) => p === '/boards/b1/view?limit=1')).toBe(true);
      expect(snap().model.columns[0].count).toBe(41);
      expect(snap().model.total).toBe(42);
      store.destroy();
    } finally {
      vi.useRealTimers();
    }
  });

  it('skips unknown cards on a scrum board: only sprint changes add cards there', async () => {
    const view = viewOf([{ id: 'c1', name: 'To Do', status_ids: [S.todo], cards: [] }], { kind: 'scrum', sprints: [{ id: 'sp1' }] });
    const { api, store } = setup({}, view);
    await store.load();
    store.handle({ kind: 'issue.created', data: { id: 'n', key: 'A-50' } });
    await store.settled();
    expect(api.calls.filter((c) => c.path.startsWith('/issues'))).toEqual([]);
  });

  it('reloads on a resync or a board change', async () => {
    const { api, store } = setup();
    await store.load();
    store.handle({ kind: 'resync' });
    store.handle({ kind: 'board.updated', data: { id: 'b1', fields: ['columns'] } });
    await store.settled();
    const loads = api.calls.filter((c) => c.path.startsWith('/boards/b1/view'));
    expect(loads.length).toBeGreaterThanOrEqual(2);
    expect(loads.at(-1).opts.headers['If-None-Match']).toBe('W/"1"');
  });
});

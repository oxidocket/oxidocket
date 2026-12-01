import { describe, expect, it, vi } from 'vitest';
import { asBoardModel, createBacklogStore, listPoints } from './backlog.js';
import { pickUp, step } from './keyboardDrag.js';

const card = (key, extra = {}) => ({ id: `id-${key}`, key, summary: key, type_id: 't', status_id: 's', priority: 'medium', assignee_id: null, estimate: 2, parent_id: null, labels: [], rank: key, sprint_id: null, ...extra });
const sprint = (id, state, extra = {}) => ({ id, name: `Sprint ${id}`, state, goal: '', start_date: null, end_date: null, issue_count: 0, points: 0, ...extra });

const BACKLOG = () => ({
  sprints: [
    { sprint: sprint('s1', 'active'), cards: [card('A-1', { sprint_id: 's1' })] },
    { sprint: sprint('s2', 'future'), cards: [card('A-2', { sprint_id: 's2' }), card('A-3', { sprint_id: 's2' })] },
  ],
  backlog: { items: [card('A-4'), card('A-5')], next_cursor: 'cur', points: 4, total: 30 },
  lookups: { users: {}, types: {}, statuses: {}, parents: {} },
  filter_applied: true,
});

function apiError(status, problem) {
  return Object.assign(new Error(problem.detail ?? 'error'), { status, problem, fieldErrors: problem.errors ?? null });
}

function setup(routes = {}) {
  let snap;
  const calls = [];
  const handler = async (method, path, body) => {
    calls.push({ method, path, body });
    const h = routes[`${method} ${path.split('?')[0]}`] ?? (method === 'GET' && path.startsWith('/boards/b/backlog') ? () => BACKLOG() : null);
    if (!h) throw new Error(`unexpected ${method} ${path}`);
    return h({ path, body });
  };
  const api = { get: (p) => handler('GET', p), post: (p, b) => handler('POST', p, b) };
  const store = createBacklogStore({ api, boardId: 'b', onChange: (s) => (snap = s) });
  return { store, calls, snap: () => snap };
}

const keys = (snap, id) => snap.lists.find((l) => l.id === id).cards.map((c) => c.key);

describe('backlog store', () => {
  it('lists the open sprints, then the backlog', async () => {
    const { store, snap } = setup();
    await store.load();
    expect(snap().lists.map((l) => l.id)).toEqual(['s1', 's2', 'backlog']);
    expect(keys(snap(), 'backlog')).toEqual(['A-4', 'A-5']);
    expect(snap().lists.at(-1)).toMatchObject({ total: 30, next: 'cur' });
  });

  it('loads more of the backlog', async () => {
    const { store, snap, calls } = setup({ 'GET /boards/b/backlog': ({ path }) => (path.includes('cursor') ? { sprints: [], backlog: { items: [card('A-6')], next_cursor: null, points: 2, total: 30 }, lookups: {} } : BACKLOG()) });
    await store.load();
    await store.loadMore();
    expect(keys(snap(), 'backlog')).toEqual(['A-4', 'A-5', 'A-6']);
    expect(calls.at(-1).path).toBe('/boards/b/backlog?cursor=cur');
    expect(snap().lists.at(-1).next).toBeNull();
  });

  it('plans backlog issues into a sprint where they were dropped', async () => {
    const { store, snap, calls } = setup({ 'POST /sprints/s2/issues': () => ({}) });
    await store.load();
    const r = await store.move(['id-A-5', 'id-A-4'], { list: 's2', index: 1 });
    expect(r.ok).toBe(true);
    expect(calls.at(-1)).toMatchObject({ path: '/sprints/s2/issues', body: { issues: ['A-5', 'A-4'], after: 'A-2' } });
    expect(keys(snap(), 's2')).toEqual(['A-2', 'A-5', 'A-4', 'A-3']);
    expect(keys(snap(), 'backlog')).toEqual([]);
    expect(snap().lists.find((l) => l.id === 's2')).toMatchObject({ count: 4, points: 8 });
    expect(snap().lists.at(-1).total).toBe(28);
  });

  it('takes issues out of a sprint, then ranks them in the backlog', async () => {
    const { store, snap, calls } = setup({ 'POST /sprints/s2/issues/remove': () => ({}), 'POST /boards/b/rank': () => [] });
    await store.load();
    await store.move(['id-A-3'], { list: 'backlog', index: 1 });
    expect(calls.slice(-2).map((c) => [c.path, c.body])).toEqual([
      ['/sprints/s2/issues/remove', { issues: ['A-3'] }],
      ['/boards/b/rank', { issues: ['A-3'], after: 'A-4' }],
    ]);
    expect(keys(snap(), 'backlog')).toEqual(['A-4', 'A-3', 'A-5']);
  });

  it('reorders within a list with one rank call', async () => {
    const { store, snap, calls } = setup({ 'POST /boards/b/rank': () => [] });
    await store.load();
    await store.move(['id-A-3'], { list: 's2', index: 0 });
    expect(calls.at(-1)).toMatchObject({ path: '/boards/b/rank', body: { issues: ['A-3'], before: 'A-2' } });
    expect(keys(snap(), 's2')).toEqual(['A-3', 'A-2']);
  });

  it('asks before taking an issue from another board\'s active sprint, then forces', async () => {
    const route = vi.fn(({ body }) => (body.force ? {} : Promise.reject(apiError(409, { title: 'Conflict', detail: 'A-4 is in the active sprint "X" of board "Y"; pass "force": true to move it' }))));
    const { store, snap } = setup({ 'POST /sprints/s1/issues': route });
    await store.load();
    const r = await store.move(['id-A-4'], { list: 's1', index: 1 });
    expect(r).toMatchObject({ ok: false, needsForce: expect.stringContaining('active sprint "X"') });
    expect(keys(snap(), 'backlog')).toEqual(['A-4', 'A-5']);
    const again = await store.move(['id-A-4'], { list: 's1', index: 1 }, { force: true });
    expect(again.ok).toBe(true);
    expect(route.mock.calls.at(-1)[0].body).toMatchObject({ force: true });
  });

  it('rolls back a refused move', async () => {
    const { store, snap } = setup({ 'POST /sprints/s1/issues': () => Promise.reject(apiError(422, { title: 'x', errors: { issues: ['A-4 is outside the board filter'] } })) });
    await store.load();
    const r = await store.move(['id-A-4'], { list: 's1', index: 0 });
    expect(r).toMatchObject({ ok: false, message: 'A-4 is outside the board filter' });
    expect(keys(snap(), 's1')).toEqual(['A-1']);
    expect(keys(snap(), 'backlog')).toEqual(['A-4', 'A-5']);
  });

  it('reloads after changes elsewhere, but not during a drag', async () => {
    vi.useFakeTimers();
    try {
      const { store, calls } = setup();
      await store.load();
      store.hold();
      store.handle({ kind: 'sprint.updated', data: { board_id: 'b' } });
      await vi.advanceTimersByTimeAsync(1000);
      expect(calls.filter((c) => c.method === 'GET')).toHaveLength(1);
      store.release();
      await vi.advanceTimersByTimeAsync(1000);
      expect(calls.filter((c) => c.method === 'GET')).toHaveLength(2);
      store.handle({ kind: 'comment.created', data: {} });
      await vi.advanceTimersByTimeAsync(1000);
      expect(calls.filter((c) => c.method === 'GET')).toHaveLength(2);
      store.destroy();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe('backlog keyboard moves', () => {
  it('steps from the end of one list into the next', async () => {
    const { store, snap } = setup();
    await store.load();
    const m = asBoardModel(snap().lists);
    let s = pickUp(m, ['id-A-1']);
    s = step(m, s, 'down');
    expect(s.target).toEqual({ col: 'all', lane: 's2', index: 0 });
  });

  it('sums points of a list', () => {
    expect(listPoints([card('A'), card('B', { estimate: null }), card('C', { estimate: 3 })])).toBe(5);
  });
});

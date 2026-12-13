// SPDX-License-Identifier: MPL-2.0

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createIssueList } from './issueList.js';
import { createIssueStore } from './issueStore.js';
import { emptyFilters } from './issueFilters.js';

const todo = { id: 's1', name: 'To Do', category: 'todo' };
const done = { id: 's2', name: 'Done', category: 'done' };
const mk = (n, extra = {}) => ({
  id: `i${n}`,
  key: `OXI-${n}`,
  number: n,
  summary: `Issue ${n}`,
  rank: String(n).padStart(4, '0'),
  status: todo,
  labels: [],
  assignee: null,
  created_at: `2026-01-${String(n).padStart(2, '0')}T00:00:00Z`,
  updated_at: `2026-01-${String(n).padStart(2, '0')}T00:00:00Z`,
  ...extra,
});

/** A fake server holding issues; lists are ordered by rank and paged. */
function fakeApi(server) {
  return {
    calls: [],
    get: vi.fn(async function (path) {
      this.calls.push(path);
      const m = /^\/issues\/(.+)$/.exec(path);
      if (m) {
        const found = server.find((i) => i.key === decodeURIComponent(m[1]));
        if (!found) throw Object.assign(new Error('gone'), { status: 404 });
        return { ...found };
      }
      const q = new URLSearchParams(path.split('?')[1]);
      if (q.get('status') === 'stale') throw Object.assign(new Error('unknown status'), { status: 422 });
      const limit = Number(q.get('limit'));
      const sorted = [...server].filter((i) => !q.get('category') || q.get('category').split(',').includes(i.status.category)).sort((a, b) => (a.rank < b.rank ? -1 : 1));
      const start = q.get('cursor') ? Number(q.get('cursor')) : 0;
      const page = sorted.slice(start, start + limit);
      return { items: page.map((i) => ({ ...i })), next_cursor: start + limit < sorted.length ? String(start + limit) : null };
    }),
    patch: vi.fn(),
  };
}

function setup({ server = [1, 2, 3, 4, 5].map((n) => mk(n)), filters = {}, pageSize = 3, me = 'me' } = {}) {
  const api = fakeApi(server);
  const store = createIssueStore({ api });
  let snap = null;
  const activity = [];
  const list = createIssueList({
    api,
    store,
    path: '/projects/OXI/issues',
    filters: { ...emptyFilters(), ...filters },
    me,
    pageSize,
    onChange: (s) => (snap = s),
    onActivity: (a) => activity.push(a),
  });
  return { api, store, list, server, activity, snap: () => snap, keys: () => snap.items.map((i) => i.key) };
}

describe('issue list', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());
  const settle = () => vi.advanceTimersByTimeAsync(200);

  it('loads a page, then more, without duplicates', async () => {
    const t = setup();
    await t.list.load();
    expect(t.keys()).toEqual(['OXI-1', 'OXI-2', 'OXI-3']);
    expect(t.snap().hasMore).toBe(true);
    await t.list.loadMore();
    expect(t.keys()).toEqual(['OXI-1', 'OXI-2', 'OXI-3', 'OXI-4', 'OXI-5']);
    expect(t.snap().hasMore).toBe(false);
  });

  it('reports a stale filter as invalid rather than an error', async () => {
    const t = setup({ filters: { status: ['stale'] } });
    await t.list.load();
    expect(t.snap().status).toBe('invalid');
  });

  it('inserts a new issue where the order puts it, only inside the loaded window', async () => {
    const t = setup();
    await t.list.load();
    t.server.push(mk(9, { rank: '0002a' }));
    t.server.push(mk(10, { rank: '9999' }));
    t.list.handle({ kind: 'issue.created', data: { id: 'i9', key: 'OXI-9', actor_id: 'ada' } });
    t.list.handle({ kind: 'issue.created', data: { id: 'i10', key: 'OXI-10', actor_id: 'ada' } });
    await settle();
    expect(t.keys()).toEqual(['OXI-1', 'OXI-2', 'OXI-9', 'OXI-3']);
    expect(t.snap().highlights.get('i9')).toMatchObject({ actorId: 'ada', kind: 'issue.created' });
    expect(t.activity.map((a) => a.issue.key)).toEqual(['OXI-9']);
  });

  it('coalesces bursts into one refetch per issue', async () => {
    const t = setup();
    await t.list.load();
    t.api.calls.length = 0;
    t.server[0].summary = 'Renamed';
    for (let n = 0; n < 5; n++) t.list.handle({ kind: 'issue.updated', data: { id: 'i1', key: 'OXI-1', fields: ['summary'], actor_id: 'ada' } });
    await settle();
    expect(t.api.calls).toEqual(['/issues/OXI-1']);
    expect(t.snap().items[0].summary).toBe('Renamed');
  });

  it('reloads instead of refetching one by one after a large burst', async () => {
    const t = setup({ pageSize: 2 });
    await t.list.load();
    t.api.calls.length = 0;
    for (let n = 0; n < 45; n++) t.list.handle({ kind: 'issue.updated', data: { id: `x${n}`, key: `OXI-${n + 100}`, fields: ['status'] } });
    await settle();
    expect(t.api.calls.every((c) => c.startsWith('/projects/'))).toBe(true);
  });

  it('removes issues that stop matching, except your own edits', async () => {
    const t = setup({ filters: { category: ['todo'] } });
    await t.list.load();
    t.server[0].status = done;
    t.server[1].status = done;
    t.list.handle({ kind: 'issue.updated', data: { id: 'i1', key: 'OXI-1', fields: ['status'], actor_id: 'ada' } });
    t.list.handle({ kind: 'issue.updated', data: { id: 'i2', key: 'OXI-2', fields: ['status'], actor_id: 'me' } });
    await settle();
    expect(t.keys()).toEqual(['OXI-2', 'OXI-3']);
    expect(t.snap().outOfFilter.has('i2')).toBe(true);
    expect(t.snap().highlights.has('i2')).toBe(false); // no highlight for your own echo
  });

  it('applies deletes, rank moves and respacing in place', async () => {
    const t = setup({ pageSize: 10 });
    await t.list.load();
    t.list.handle({ kind: 'issue.deleted', data: { id: 'i2', key: 'OXI-2' } });
    t.list.handle({ kind: 'issue.ranked', data: { id: 'i5', key: 'OXI-5', rank: '0000' } });
    expect(t.keys()).toEqual(['OXI-5', 'OXI-1', 'OXI-3', 'OXI-4']);
    t.list.handle({ kind: 'issues.reranked', data: { project_id: 'p', ranks: [{ id: 'i1', rank: '0100' }, { id: 'i3', rank: '0050' }] } });
    expect(t.keys()).toEqual(['OXI-5', 'OXI-4', 'OXI-3', 'OXI-1']);
    expect(t.api.calls.filter((c) => c.startsWith('/issues/'))).toEqual([]);
  });

  it('refetches the list when respacing is too large to list, and on resync', async () => {
    const t = setup();
    await t.list.load();
    await t.list.loadMore();
    t.api.calls.length = 0;
    await t.list.handle({ kind: 'issues.reranked', data: null });
    expect(t.api.calls.length).toBe(2); // enough pages to keep the 5 rows shown
    expect(t.keys()).toHaveLength(5);
    t.api.calls.length = 0;
    await t.list.handle({ kind: 'resync' });
    expect(t.api.calls.length).toBe(2);
  });

  it('treats board moves that change the project order or the issue as issue updates', async () => {
    const t = setup({ pageSize: 10 });
    await t.list.load();
    t.api.calls.length = 0;
    t.server[0].status = done;
    t.list.handle({ kind: 'board.card_moved', data: { id: 'i1', key: 'OXI-1', fields: ['status', 'rank'], status_id: 's2', rank: '0001', rank_scope: 'board', actor_id: 'ada' } });
    t.list.handle({ kind: 'board.card_moved', data: { id: 'i2', key: 'OXI-2', fields: ['rank'], rank: '0009', rank_scope: 'project', actor_id: 'ada' } });
    t.list.handle({ kind: 'board.card_moved', data: { id: 'i3', key: 'OXI-3', fields: ['rank'], rank: 'zzzz', rank_scope: 'board', actor_id: 'ada' } });
    await settle();
    expect(t.api.calls.sort()).toEqual(['/issues/OXI-1', '/issues/OXI-2']);
    expect(t.snap().items[0].status.id).toBe('s2');
  });

  it('lets screens map their own events onto issue changes', async () => {
    const api = fakeApi([1, 2].map((n) => mk(n)));
    const store = createIssueStore({ api });
    const list = createIssueList({
      api,
      store,
      path: '/p',
      filters: emptyFilters(),
      mapEvent: (ev) => (ev.kind === 'sprint.issue_added' ? { kind: 'issue.updated', data: { id: ev.data.issue_id, key: ev.data.key, fields: ['sprint'] } } : undefined),
    });
    await list.load();
    api.calls.length = 0;
    list.handle({ kind: 'sprint.issue_added', data: { issue_id: 'i2', key: 'OXI-2' } });
    await settle();
    expect(api.calls).toEqual(['/issues/OXI-2']);
  });

  it('shows edits from the shared store immediately', async () => {
    const t = setup();
    await t.list.load();
    t.store.merge('i3', { summary: 'Edited elsewhere' });
    expect(t.snap().items[2].summary).toBe('Edited elsewhere');
  });

  it('drops an issue that disappeared before it could be refetched', async () => {
    const t = setup();
    await t.list.load();
    t.server.splice(0, 1);
    t.list.handle({ kind: 'issue.updated', data: { id: 'i1', key: 'OXI-1', fields: ['summary'] } });
    await settle();
    expect(t.keys()).toEqual(['OXI-2', 'OXI-3']);
  });
});

describe('issue list over a query the client cannot evaluate (OQL search)', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());
  const settle = () => vi.advanceTimersByTimeAsync(200);

  function setupQuery() {
    const server = [3, 1, 2].map((n) => mk(n));
    const api = fakeApi(server);
    const store = createIssueStore({ api });
    let snap = null;
    const unknown = [];
    const fetchPage = vi.fn(async (after, limit) => {
      const start = after ? Number(after) : 0;
      return { items: server.slice(start, start + limit).map((i) => ({ ...i })), next_cursor: start + limit < server.length ? String(start + limit) : null };
    });
    const list = createIssueList({
      api,
      store,
      path: '',
      filters: emptyFilters(),
      fetchPage,
      matches: () => null,
      onUnknown: (view) => unknown.push(view.key),
      me: 'me',
      pageSize: 2,
      onChange: (s) => (snap = s),
    });
    return { api, list, server, fetchPage, unknown, keys: () => snap.items.map((i) => i.key), snap: () => snap };
  }

  it('reports changes to issues it does not hold without fetching them, however many', async () => {
    const t = setupQuery();
    await t.list.load();
    for (let n = 10; n < 70; n++) t.list.handle({ kind: 'issue.updated', data: { id: `i${n}`, key: `OXI-${n}`, fields: ['status'], actor_id: 'ada' } });
    await settle();
    expect(t.unknown).toHaveLength(60);
    expect(t.api.calls.filter((p) => p.startsWith('/issues/'))).toEqual([]);
    // Not a reason to re-run the query either.
    expect(t.fetchPage).toHaveBeenCalledTimes(1);
  });

  it('pages through the injected fetch, in the server’s order', async () => {
    const t = setupQuery();
    await t.list.load();
    await t.list.loadMore();
    expect(t.keys()).toEqual(['OXI-3', 'OXI-1', 'OXI-2']);
    expect(t.fetchPage.mock.calls.map((c) => c[0])).toEqual([null, '2']);
  });

  it('updates rows in place and reports changes it cannot place', async () => {
    const t = setupQuery();
    await t.list.load();
    t.server[1].summary = 'Renamed';
    t.list.handle({ kind: 'issue.updated', data: { id: 'i1', key: 'OXI-1', fields: ['summary'], actor_id: 'ada' } });
    t.server.push(mk(9));
    t.list.handle({ kind: 'issue.created', data: { id: 'i9', key: 'OXI-9', actor_id: 'ada' } });
    await settle();
    expect(t.keys()).toEqual(['OXI-3', 'OXI-1']);
    expect(t.snap().items[1].summary).toBe('Renamed');
    expect(t.snap().highlights.has('i1')).toBe(true);
    expect(t.unknown).toEqual(['OXI-9']);
    expect(t.api.calls).not.toContain('/issues/OXI-9');
  });
});

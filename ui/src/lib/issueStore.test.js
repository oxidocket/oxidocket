// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it, vi } from 'vitest';
import { createIssueStore } from './issueStore.js';

const base = { id: 'i1', key: 'OXI-1', summary: 'Old', priority: 'low', updated_at: '2026-01-01T00:00:00Z' };

function deferred() {
  let resolve, reject;
  const promise = new Promise((res, rej) => ((resolve = res), (reject = rej)));
  return { promise, resolve, reject };
}

function setup() {
  const calls = [];
  const api = {
    get: vi.fn(async () => ({ ...base, description: 'full' })),
    patch: vi.fn((path, body) => {
      const d = deferred();
      calls.push({ path, body, ...d });
      return d.promise;
    }),
  };
  const store = createIssueStore({ api });
  const seen = [];
  store.subscribe((id, v) => seen.push(v && { ...v }));
  return { api, store, calls, seen };
}

describe('issue store', () => {
  it('looks issues up by id or key, case-insensitively', () => {
    const { store } = setup();
    store.put(base);
    expect(store.get('i1').summary).toBe('Old');
    expect(store.get('oxi-1').summary).toBe('Old');
  });

  it('shows an edit at once and replaces it with the server answer', async () => {
    const { store, calls, seen } = setup();
    store.put(base);
    const done = store.update('OXI-1', { priority: 'high' }, { priority: 'high' });
    expect(store.get('OXI-1').priority).toBe('high');
    expect(store.isPending('OXI-1')).toBe(true);
    expect(calls[0].path).toBe('/issues/OXI-1');
    calls[0].resolve({ ...base, priority: 'high', updated_at: '2026-01-02T00:00:00Z' });
    await done;
    expect(store.get('i1').priority).toBe('high');
    expect(store.isPending('i1')).toBe(false);
    expect(seen.map((v) => v.priority)).toEqual(['low', 'high', 'high']);
  });

  it('rolls back only the failed edit, keeping live updates and other edits', async () => {
    const { store, calls } = setup();
    store.put(base);
    const a = store.update('i1', { priority: 'high' }, { priority: 'high' });
    const b = store.update('i1', { summary: 'New' }, { summary: 'New' });
    // A live update from someone else lands meanwhile.
    store.put({ ...base, labels: ['ui'], updated_at: '2026-01-03T00:00:00Z' });
    expect(store.get('i1')).toMatchObject({ priority: 'high', summary: 'New', labels: ['ui'] });
    calls[0].reject(new Error('nope'));
    await expect(a).rejects.toThrow('nope');
    expect(store.get('i1')).toMatchObject({ priority: 'low', summary: 'New', labels: ['ui'] });
    calls[1].resolve({ ...base, summary: 'New', labels: ['ui'], updated_at: '2026-01-04T00:00:00Z' });
    await b;
    expect(store.get('i1')).toMatchObject({ priority: 'low', summary: 'New' });
  });

  it('ignores stale copies and keeps a known description for unchanged slim copies', () => {
    const { store } = setup();
    store.put({ ...base, description: 'full', updated_at: '2026-01-05T00:00:00Z' });
    store.put({ ...base, summary: 'stale', updated_at: '2026-01-01T00:00:00Z' });
    expect(store.get('i1').summary).toBe('Old');
    store.put({ ...base, summary: 'slim', updated_at: '2026-01-05T00:00:00Z' });
    expect(store.get('i1')).toMatchObject({ summary: 'slim', description: 'full' });
    store.put({ ...base, summary: 'changed', updated_at: '2026-01-06T00:00:00Z' });
    expect('description' in store.get('i1')).toBe(false);
  });

  it('keeps the files of a description it keeps', () => {
    const { store } = setup();
    const files = { attachments: [{ id: 'f1', available: false }], attachments_complete: false };
    store.put({ ...base, description: 'full', ...files });
    store.put({ ...base, summary: 'slim' });
    expect(store.get('i1')).toMatchObject({ summary: 'slim', description: 'full', ...files });
    // Lists with descriptions do not say which files there are.
    store.put({ ...base, summary: 'long', description: 'full' });
    expect(store.get('i1')).toMatchObject({ summary: 'long', ...files });
    store.put({ ...base, summary: 'changed', updated_at: '2026-01-06T00:00:00Z' });
    expect('attachments' in store.get('i1') || 'attachments_complete' in store.get('i1')).toBe(false);
  });

  it('fetches a description that a list copy left out, and asks for nothing it has', async () => {
    const { store, api } = setup();
    api.get.mockResolvedValue({ ...base, description: '', updated_at: '2026-01-06T00:00:00Z' });
    store.put({ ...base, description: 'full' });
    expect((await store.full('OXI-1')).description).toBe('full');
    expect(api.get).not.toHaveBeenCalled();
    store.put({ ...base, updated_at: '2026-01-06T00:00:00Z' });
    // An empty one is known, too.
    expect((await store.full('OXI-1')).description).toBe('');
    expect((await store.full('OXI-1')).description).toBe('');
    expect(api.get).toHaveBeenCalledTimes(1);
  });

  it('fails rather than give an issue without its description', async () => {
    const { store, api } = setup();
    api.get.mockResolvedValue({ ...base });
    store.put(base);
    await expect(store.full('OXI-1')).rejects.toThrow('did not load');
  });

  it('refetches for a change that arrived after the request in flight started', async () => {
    let now = 1000;
    const pending = [];
    const api = {
      get: vi.fn(() => new Promise((res) => pending.push(res))),
      patch: vi.fn(),
    };
    const store = createIssueStore({ api, now: () => now });
    const first = store.refresh('OXI-1', { since: 1000 }); // change #1 seen at t=1000
    now = 1005;
    const again = store.refresh('OXI-1', { since: 1000 }); // same change seen by another screen
    expect(api.get).toHaveBeenCalledTimes(1);
    const second = store.refresh('OXI-1', { since: 1005 }); // change #2 arrived after #1's request started
    expect(api.get).toHaveBeenCalledTimes(2);
    pending[1]({ ...base, priority: 'high', updated_at: '2026-01-03T00:00:00Z' });
    pending[0]({ ...base, priority: 'low', updated_at: '2026-01-02T00:00:00Z' });
    await Promise.all([first, again, second]);
    expect(store.get('OXI-1').priority).toBe('high');
    // A later request for the same change reuses the finished fetch.
    now = 2000;
    await store.refresh('OXI-1', { since: 1005 });
    expect(api.get).toHaveBeenCalledTimes(2);
  });

  it('strips bidi controls from summaries so they display as written', () => {
    const { store } = setup();
    store.put({ ...base, summary: 'Pay \u202Etxt.exe', parent: { id: 'p', key: 'OXI-9', summary: '\u2066x\u2069' } });
    expect(store.get('i1').summary).toBe('Pay txt.exe');
    expect(store.get('i1').parent.summary).toBe('x');
  });

  it('coalesces concurrent refreshes', async () => {
    const { store, api } = setup();
    await Promise.all([store.refresh('OXI-1'), store.refresh('OXI-1')]);
    expect(api.get).toHaveBeenCalledTimes(1);
    expect(store.get('OXI-1').description).toBe('full');
  });

  it('merges server fields from events, under pending edits', () => {
    const { store } = setup();
    store.put(base);
    store.update('i1', { priority: 'high' }, { priority: 'high' }).catch(() => {});
    store.merge('i1', { rank: 'zz', priority: 'low' });
    expect(store.get('i1')).toMatchObject({ rank: 'zz', priority: 'high' });
    store.merge('nope', { rank: 'a' });
  });

  it('lists known labels, most used first', () => {
    const { store } = setup();
    store.put({ ...base, labels: ['ui', 'api'] });
    store.put({ ...base, id: 'i2', key: 'OXI-2', labels: ['api'] });
    expect(store.knownLabels()).toEqual(['api', 'ui']);
  });

  it('forgets removed issues and tells subscribers', () => {
    const { store, seen } = setup();
    store.put(base);
    store.remove('OXI-1');
    expect(store.get('i1')).toBeUndefined();
    expect(seen.at(-1)).toBeNull();
  });

  it('follows a key change (issue moved)', () => {
    const { store } = setup();
    store.put(base);
    store.put({ ...base, key: 'NEW-9', updated_at: '2026-02-01T00:00:00Z' });
    expect(store.get('OXI-1')).toBeUndefined();
    expect(store.get('NEW-9').id).toBe('i1');
  });

  it('forgets everything, also that something is on its way', async () => {
    const { store, api } = setup();
    store.put(base);
    // To someone who left before the answer it never comes (lib/api.js).
    api.get.mockReturnValueOnce(new Promise(() => {}));
    store.refresh('OXI-1');
    store.clear();
    expect(store.get('OXI-1')).toBeUndefined();
    expect(store.knownLabels()).toEqual([]);
    expect((await store.refresh('OXI-1')).description).toBe('full');
  });
});

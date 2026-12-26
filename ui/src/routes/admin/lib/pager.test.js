// SPDX-License-Identifier: MPL-2.0

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createPager, poll } from './pager.svelte.js';

const deferred = () => {
  let resolve;
  const promise = new Promise((r) => (resolve = r));
  return { promise, resolve };
};

describe('createPager', () => {
  it('drops a stale response when reset again, and aborts its request', async () => {
    const calls = [];
    const pager = createPager((cursor, signal) => {
      const d = deferred();
      calls.push({ d, signal });
      return d.promise;
    });
    pager.reset();
    const second = pager.reset();
    expect(calls[0].signal.aborted).toBe(true);
    calls[1].d.resolve({ items: ['new'], next_cursor: null });
    calls[0].d.resolve({ items: ['stale'], next_cursor: null });
    await second;
    await Promise.resolve();
    expect(pager.state.items).toEqual(['new']);
  });

  it('prepends a created item and counts it, then removes it again', async () => {
    const pager = createPager(async () => ({ items: ['a', 'b'], next_cursor: null, total: 2 }));
    await pager.reset();
    pager.prepend('c');
    expect(pager.state.items).toEqual(['c', 'a', 'b']);
    expect(pager.state.total).toBe(3);
    pager.remove((x) => x === 'c');
    expect(pager.state.total).toBe(2);
  });

  it('shows and counts each item once, whatever brought it', async () => {
    const pages = { first: { items: [{ id: 'new' }, { id: 'a' }], next_cursor: 'more', total: 3 }, more: { items: [{ id: 'a' }, { id: 'b' }], next_cursor: null, total: 3 } };
    const pager = createPager(async (cursor) => pages[cursor ?? 'first']);
    await pager.reset();
    pager.prepend({ id: 'new' });
    expect(pager.state.total).toBe(3);
    await pager.more();
    expect(pager.state.items.map((x) => x.id)).toEqual(['new', 'a', 'b']);
  });

  it('refreshes the first page in place, without a loading state', async () => {
    let n = 0;
    const pager = createPager(async () => ({ items: [`v${++n}`], next_cursor: 'c', total: n }));
    await pager.reset();
    const p = pager.refresh();
    expect(pager.state.status).toBe('ready');
    expect(pager.state.items).toEqual(['v1']);
    await p;
    expect(pager.state.items).toEqual(['v2']);
    expect(pager.state.total).toBe(2);
  });

  it('stops loading more at the cap', async () => {
    let n = 0;
    const pager = createPager(async () => ({ items: [++n, ++n, ++n], next_cursor: 'more' }), { max: 5 });
    await pager.reset();
    await pager.more();
    expect(pager.state.items).toHaveLength(6);
    expect(pager.state.capped).toBe(true);
    await pager.more();
    expect(pager.state.items).toHaveLength(6);
  });
});

describe('poll', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal('document', { visibilityState: 'visible' });
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it('never overlaps runs: the next starts only after the last finished', async () => {
    let running = 0;
    let maxRunning = 0;
    let runs = 0;
    const slow = deferred();
    const stop = poll(async () => {
      runs++;
      running++;
      maxRunning = Math.max(maxRunning, running);
      if (runs === 1) await slow.promise;
      running--;
    }, 1000);
    await vi.advanceTimersByTimeAsync(5000);
    expect(runs).toBe(1);
    slow.resolve();
    await vi.advanceTimersByTimeAsync(2100);
    expect(runs).toBe(3);
    expect(maxRunning).toBe(1);
    stop();
    await vi.advanceTimersByTimeAsync(5000);
    expect(runs).toBe(3);
  });

  it('skips runs while disabled or hidden', async () => {
    let runs = 0;
    let on = false;
    const stop = poll(async () => runs++, 1000, () => on);
    await vi.advanceTimersByTimeAsync(3000);
    expect(runs).toBe(0);
    on = true;
    document.visibilityState = 'hidden';
    await vi.advanceTimersByTimeAsync(3000);
    expect(runs).toBe(0);
    document.visibilityState = 'visible';
    await vi.advanceTimersByTimeAsync(1000);
    expect(runs).toBe(1);
    stop();
  });
});

// Cursor paging for the console lists (users, audit, jobs, sessions).
//   const pager = createPager((cursor) => fetchPage('/admin/jobs', params, { cursor }));
//   pager.reset()   // first page (drops anything stale in flight)
//   pager.more()    // next page, if any
// `pager.state` is reactive: { items, cursor, total, status, error }.

import { untrack } from 'svelte';

/** @param {(cursor: string|null) => Promise<{ items: any[], next_cursor: string|null, total?: number }>} fetcher */
export function createPager(fetcher) {
  const state = $state({
    /** @type {any[]} */ items: [],
    /** @type {string|null} */ cursor: null,
    /** @type {number|null} */ total: null,
    /** @type {'idle'|'loading'|'more'|'ready'|'error'} */ status: 'idle',
    error: '',
  });
  let gen = 0;

  async function load(g) {
    try {
      // Called from effects: the pager's own state must not become their dependency.
      const page = await untrack(() => fetcher(state.cursor));
      if (g !== gen) return;
      state.items = [...state.items, ...page.items];
      state.cursor = page.next_cursor;
      if (page.total != null) state.total = page.total;
      state.status = 'ready';
    } catch (e) {
      if (g !== gen) return;
      state.error = e?.message ?? 'Something went wrong';
      state.status = 'error';
    }
  }

  return {
    state,
    reset() {
      return untrack(() => {
        const g = ++gen;
        state.items = [];
        state.cursor = null;
        state.total = null;
        state.status = 'loading';
        return load(g);
      });
    },
    more() {
      return untrack(() => {
        if (!state.cursor || state.status === 'loading' || state.status === 'more') return Promise.resolve();
        state.status = 'more';
        return load(gen);
      });
    },
    /** Replace items in place (after an action changed one). */
    update(fn) {
      state.items = state.items.map(fn);
    },
    remove(pred) {
      const before = state.items.length;
      state.items = state.items.filter((x) => !pred(x));
      if (state.total != null) state.total -= before - state.items.length;
    },
  };
}

/**
 * Attachment for a sentinel element below a list: loads the next page as it
 * scrolls into view. Usage: `<div {@attach infinite(() => pager.more())}></div>`.
 */
export function infinite(onVisible) {
  return (el) => {
    if (typeof IntersectionObserver === 'undefined') return;
    const io = new IntersectionObserver((entries) => entries.some((e) => e.isIntersecting) && onVisible(), { rootMargin: '400px 0px' });
    io.observe(el);
    return () => io.disconnect();
  };
}

// SPDX-License-Identifier: MPL-2.0

// Cursor paging for the console lists (users, audit, jobs, sessions).
//   const pager = createPager((cursor, signal) => fetchPage('/admin/jobs', params, { cursor, signal }));
//   pager.reset()    // first page; aborts anything in flight
//   pager.more()     // next page, if any
//   pager.refresh()  // refetch the first page in place (no loading state)
// `pager.state` is reactive: { items, cursor, total, status, error }.
// `max` caps how many items load (then `state.capped` is true).
import { untrack } from 'svelte';
import { withMore, withNew } from '../../../lib/lists.js';

/**
 * @param {(cursor: string|null, signal: AbortSignal) => Promise<{ items: any[], next_cursor: string|null, total?: number }>} fetcher
 * @param {{ max?: number }} [opts]
 */
export function createPager(fetcher, { max = Infinity } = {}) {
  const state = $state({
    /** @type {any[]} */ items: [],
    /** @type {string|null} */ cursor: null,
    /** @type {number|null} */ total: null,
    /** @type {'idle'|'loading'|'more'|'ready'|'error'} */ status: 'idle',
    error: '',
    capped: false,
  });
  let ctrl = new AbortController();

  function fresh() {
    ctrl.abort();
    ctrl = new AbortController();
    return ctrl;
  }

  async function load(c, { replace = false } = {}) {
    try {
      // Called from effects: the pager's own state must not become their dependency.
      const page = await untrack(() => fetcher(replace ? null : state.cursor, c.signal));
      if (c.signal.aborted) return;
      state.items = replace ? page.items : withMore(state.items, page.items);
      state.cursor = page.next_cursor;
      if (page.total != null) state.total = page.total;
      state.capped = state.items.length >= max && !!state.cursor;
      state.status = 'ready';
    } catch (e) {
      if (c.signal.aborted || e?.name === 'AbortError') return;
      state.error = e?.message ?? 'Something went wrong';
      state.status = 'error';
    }
  }

  return {
    state,
    reset() {
      return untrack(() => {
        const c = fresh();
        state.items = [];
        state.cursor = null;
        state.total = null;
        state.capped = false;
        state.status = 'loading';
        return load(c);
      });
    },
    more() {
      return untrack(() => {
        if (!state.cursor || state.capped || state.status === 'loading' || state.status === 'more') return Promise.resolve();
        state.status = 'more';
        return load(ctrl);
      });
    },
    /** Refetch the first page and replace the list, keeping it on screen meanwhile. */
    refresh() {
      return untrack(() => load(fresh(), { replace: true }));
    },
    /** Cancel whatever is in flight (leaving the screen, filters changing). */
    abort() {
      ctrl.abort();
    },
    /** Replace items in place (after an action changed one). */
    update(fn) {
      state.items = state.items.map(fn);
    },
    /** Show a just-created item first and count it in the total. */
    prepend(item) {
      const before = state.items.length;
      state.items = withNew(state.items, item, { first: true });
      if (state.total != null) state.total += state.items.length - before;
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

/**
 * Run `task` now and again `every` ms after each run finishes (never
 * overlapping), while `enabled()` and the tab is visible. Returns a stop
 * function. A hidden tab skips runs until it's visible again.
 */
export function poll(task, every, enabled = () => true) {
  let timer = null;
  let stopped = false;
  const tick = async () => {
    if (stopped) return;
    if (enabled() && document.visibilityState === 'visible') {
      try {
        await task();
      } catch {
        /* the next run tries again */
      }
    }
    if (!stopped) timer = setTimeout(tick, every);
  };
  timer = setTimeout(tick, every);
  return () => {
    stopped = true;
    clearTimeout(timer);
  };
}

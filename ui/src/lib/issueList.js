// SPDX-License-Identifier: MPL-2.0

// A filtered, ordered, paged issue list that stays live. Framework-free:
// screens (the project list, boards) feed it SSE events and render its
// snapshots. Items are the shared store's views, so edits anywhere show here.
//
// Live updates arrive as slim events (ids and changed fields). They are
// coalesced briefly; each changed issue is refetched once and then placed:
// inserted where the order puts it if that falls inside the loaded pages,
// moved, or removed when it no longer matches the filters. Changes you make
// yourself stay visible (flagged `outOfFilter`) so a row doesn't vanish
// under your cursor. A burst bigger than `bulkThreshold` reloads instead.
import { apiQuery, compareIssues, matchesFilters } from './issueFilters.js';

/**
 * Events other features publish that mean "this issue changed" to a list.
 * A board move reaches the project topic as `board.card_moved` instead of
 * `issue.updated`; its rank only matters here when it is the project rank.
 * Returns the event to handle, or null to ignore it.
 */
export function defaultMapEvent(ev) {
  if (ev.kind !== 'board.card_moved') return ev;
  const d = ev.data ?? {};
  const fields = (d.fields ?? []).filter((f) => f !== 'rank' || d.rank_scope === 'project');
  if (!fields.length) return null;
  return { ...ev, kind: 'issue.updated', data: { ...d, id: d.id ?? d.issue_id, fields } };
}

/**
 * @param {{ api: any, store: any, path: string, filters: import('./issueFilters.js').Filters, me?: string,
 *           pageSize?: number, flushMs?: number, highlightMs?: number, bulkThreshold?: number,
 *           mapEvent?: (ev: any) => any, onChange?: (s: any) => void, onActivity?: (a: { issue: any, actorId: string, kind: string, fields: string[] }) => void,
 *           fetchPage?: (cursor: string|null, limit: number) => Promise<{ items: any[], next_cursor?: string|null }>,
 *           matches?: (issue: any, ctx: { me?: string, present: boolean }) => boolean|null, onUnknown?: (issue: any) => void,
 *           timers?: { setTimeout: Function, clearTimeout: Function } }} opts
 *
 * A list over a query the client cannot evaluate (OQL search) injects
 * `fetchPage`, a `matches` that returns null ("can't tell") and `onUnknown`:
 * changed rows then update in place, and changes to issues not in the list
 * go to `onUnknown({ id, key, kind, fields })` without being fetched (nor re-running the
 * query on a burst of them).
 */
export function createIssueList(opts) {
  const {
    api,
    store,
    path,
    filters,
    me,
    pageSize = 100,
    flushMs = 120,
    highlightMs = 6000,
    bulkThreshold = 40,
    mapEvent,
    onChange = () => {},
    onActivity = () => {},
    timers = globalThis,
    fetchPage: fetchQuery,
    matches = (issue, ctx) => matchesFilters(issue, filters, ctx),
    onUnknown,
  } = opts;
  const compare = compareIssues(filters.order);

  let items = [];
  let cursor = null;
  /** @type {'loading'|'ready'|'error'|'invalid'} */
  let status = 'loading';
  let error = null;
  let loadingMore = false;
  let token = 0;
  const outOfFilter = new Set();
  /** id -> { actorId, fields, kind, at } */
  let highlights = new Map();
  const queue = new Map();
  let flushTimer = null;
  let destroyed = false;

  const snapshot = () => ({ items, status, error, loadingMore, hasMore: !!cursor, highlights, outOfFilter: new Set(outOfFilter) });
  const changed = () => !destroyed && onChange(snapshot());

  const unsubscribe = store.subscribe((id, view) => {
    const i = items.findIndex((x) => x.id === id);
    if (i < 0) return;
    items = view ? items.with(i, view) : items.toSpliced(i, 1);
    if (!view) outOfFilter.delete(id);
    changed();
  });

  async function fetchPage(after, limit = pageSize) {
    if (fetchQuery) return fetchQuery(after ?? null, limit);
    return api.get(`${path}${apiQuery(filters, { limit, cursor: after })}`);
  }

  /** (Re)load from the top; keeps at least `keep` rows if they were loaded before (after a resync). */
  async function load({ keep = 0 } = {}) {
    const mine = ++token;
    if (!items.length) status = 'loading';
    changed();
    try {
      let page = await fetchPage(null);
      let rows = [...page.items];
      while (page.next_cursor && rows.length < keep) {
        page = await fetchPage(page.next_cursor);
        rows.push(...page.items);
      }
      if (mine !== token) return;
      items = store.putMany(rows);
      cursor = page.next_cursor ?? null;
      outOfFilter.clear();
      status = 'ready';
      error = null;
    } catch (e) {
      if (mine !== token) return;
      error = e;
      status = e?.status === 422 ? 'invalid' : items.length ? 'ready' : 'error';
    }
    changed();
  }

  async function loadMore() {
    if (!cursor || loadingMore) return;
    loadingMore = true;
    changed();
    const mine = token;
    try {
      const page = await fetchPage(cursor);
      if (mine !== token) return;
      const have = new Set(items.map((i) => i.id));
      items = [...items, ...store.putMany(page.items.filter((i) => !have.has(i.id)))];
      cursor = page.next_cursor ?? null;
    } catch (e) {
      error = e;
    } finally {
      loadingMore = false;
      changed();
    }
  }

  /** Could `issue` be inside the loaded window of the order? */
  const inWindow = (issue) => !cursor || !items.length || compare(issue, items[items.length - 1]) < 0;

  function insertSorted(list, issue) {
    const i = list.findIndex((x) => compare(issue, x) < 0);
    return i < 0 ? [...list, issue] : list.toSpliced(i, 0, issue);
  }

  /** Put a fresh copy of an issue where it belongs (or take it out). */
  function place(view, { actorId, kind, fields }) {
    const present = items.some((x) => x.id === view.id);
    const mineEdit = !!me && actorId === me;
    const match = matches(view, { me, present });
    if (match === null && !present) return onUnknown?.(view);
    let list = items.filter((x) => x.id !== view.id);
    if (match === null) {
      list = items.map((x) => (x.id === view.id ? view : x)); // keep its place
    } else if (match) {
      outOfFilter.delete(view.id);
      if (present || inWindow(view)) list = insertSorted(list, view);
    } else if (present && (mineEdit || store.isPending(view.id))) {
      outOfFilter.add(view.id);
      list = items; // keep its place
    } else {
      outOfFilter.delete(view.id);
    }
    const shown = list.some((x) => x.id === view.id);
    items = list;
    if (shown && actorId && !mineEdit) {
      highlights = new Map(highlights).set(view.id, { actorId, kind, fields: fields ?? [], at: Date.now() });
      timers.setTimeout(() => {
        const h = highlights.get(view.id);
        if (!h || Date.now() - h.at < highlightMs - 50) return;
        highlights = new Map(highlights);
        highlights.delete(view.id);
        changed();
      }, highlightMs);
    }
    if (actorId && !mineEdit && (shown || present)) onActivity({ issue: view, actorId, kind, fields: fields ?? [], removed: !shown });
  }

  async function flush() {
    flushTimer = null;
    let batch = [...queue.values()];
    queue.clear();
    if (onUnknown) {
      // Issues the list does not hold: report, don't fetch.
      const held = new Set(items.map((x) => x.id));
      for (const info of batch) if (!held.has(info.id)) onUnknown({ id: info.id, key: info.key, kind: info.kind, fields: info.fields });
      batch = batch.filter((info) => held.has(info.id));
    }
    if (!batch.length || destroyed) return;
    if (batch.length > bulkThreshold) return load({ keep: items.length });
    await Promise.all(
      batch.map(async (info) => {
        try {
          const view = await store.refresh(info.key ?? info.id, { since: info.since });
          if (!destroyed && view) place(view, info);
        } catch (e) {
          if (e?.status === 404) store.remove(info.id);
        }
      }),
    );
    changed();
  }

  function enqueue(data, kind, receivedAt) {
    const id = data?.id;
    if (!id) return;
    const prev = queue.get(id);
    queue.set(id, {
      id,
      key: data.key,
      kind: prev?.kind === 'issue.created' ? prev.kind : kind,
      actorId: data.actor_id ?? prev?.actorId,
      fields: [...new Set([...(prev?.fields ?? []), ...(data.fields ?? [])])],
      // The fetch must start after the latest change it covers.
      since: Math.max(prev?.since ?? 0, receivedAt ?? Date.now()),
    });
    if (!flushTimer) flushTimer = timers.setTimeout(flush, flushMs);
  }

  function resort() {
    items = [...items].sort(compare);
  }

  /**
   * Feed an SSE event (from live.subscribe). `mapEvent` lets a screen turn
   * its own events into issue changes (return undefined to use the default
   * mapping, null to ignore).
   */
  function handle(raw) {
    const custom = mapEvent?.(raw);
    const ev = custom === undefined ? defaultMapEvent(raw) : custom;
    if (!ev) return;
    const d = ev.data;
    switch (ev.kind) {
      case 'resync':
        return load({ keep: items.length });
      case 'issue.created':
      case 'issue.updated':
        return enqueue(d, ev.kind, ev.receivedAt);
      case 'issue.deleted':
        if (d?.id) store.remove(d.id);
        if (d?.actor_id && d.actor_id !== me) onActivity({ issue: { id: d.id, key: d.key }, actorId: d.actor_id, kind: ev.kind, fields: [] });
        return;
      case 'issue.ranked':
        if (!d?.id) return;
        if (items.some((x) => x.id === d.id)) {
          store.merge(d.id, { rank: d.rank });
          if (filters.order === 'rank') resort();
          return changed();
        }
        return enqueue(d, 'issue.updated', ev.receivedAt);
      case 'issues.reranked':
        if (!Array.isArray(d?.ranks)) return load({ keep: items.length });
        for (const r of d.ranks) store.merge(r.id, { rank: r.rank });
        if (filters.order === 'rank') resort();
        return changed();
      default:
    }
  }

  return {
    load,
    loadMore,
    handle,
    snapshot,
    destroy() {
      destroyed = true;
      token++; // what is on its way is for nobody
      timers.clearTimeout(flushTimer);
      unsubscribe();
    },
  };
}

// SPDX-License-Identifier: MPL-2.0

// A live board: loads the view (revalidating with its ETag), loads more
// cards per column, moves cards optimistically with rollback, and applies
// other people's changes as they arrive. Framework-free (tested in
// store.test.js); the board screen renders its snapshots.
//
// Timing rules:
// - While a drag is in progress (`hold`), events wait and apply on drop, so
//   nothing moves under the pointer.
// - Events about a card whose own move is in flight wait for that move to
//   settle, so the card doesn't jump back and forth (our own move comes
//   back over SSE too).

import { onForget, samePerson } from '../forget.js';
import {
  applyEvent,
  applyMoved,
  applyStats,
  appendPage,
  cardFromIssue,
  cellKey,
  cellOf,
  findCard,
  fromView,
  inScope,
  neighbours,
  placeCard,
  removeCard,
  settleCard,
} from './model.js';

const FLASH_MS = 1800;
const CACHED_VIEWS = 6;

/**
 * Recently seen board views with their ETags, so going back to a board
 * shows it at once and only revalidates (304 when nothing changed).
 * @type {Map<string, { etag: string|null, data: any }>}
 */
export const viewCache = new Map();
onForget(() => viewCache.clear());

function remember(cache, key, entry) {
  cache.delete(key);
  cache.set(key, entry);
  while (cache.size > CACHED_VIEWS) cache.delete(cache.keys().next().value);
}
const OWN_MS = 5000;
const RECONCILE_MS = 800;

/** Why a request failed, in words (field errors first: they say the most). */
export function failureText(e) {
  const fields = e?.fieldErrors ? Object.values(e.fieldErrors).flat() : [];
  return fields[0] ?? e?.problem?.detail ?? e?.message ?? 'Something went wrong';
}

/**
 * @param {{ api: any, boardId: string, sprintId?: string|null, limit?: number, me?: string|null,
 *           cache?: Map<string, any>|null, onChange: (snap: any) => void,
 *           timers?: { setTimeout: Function, clearTimeout: Function } }} opts
 */
export function createBoardStore({ api, boardId, sprintId = null, limit = 200, me = null, cache = null, onChange, timers = globalThis }) {
  let snap = { status: 'loading', model: null, error: null, loading: new Set(), flash: new Set() };
  let etag = null;
  let held = false;
  let destroyed = false;
  /** @type {any[]} */ let queue = [];
  /** @type {any[]} */ let deferred = [];
  const inflight = new Set();
  const own = new Map(); // card id → time of our last move
  const work = new Set();
  const fetching = new Set();
  const flashTimers = new Set();
  let loading = null;
  let reloadAgain = false;
  let recountTimer = null;
  let recountPending = false;

  const emit = (patch) => {
    if (destroyed) return;
    snap = { ...snap, ...patch };
    onChange(snap);
  };
  const setModel = (model) => model !== snap.model && emit({ model });
  const track = (p) => {
    work.add(p);
    // Settle tracking on both outcomes without leaving a rejected copy unhandled.
    const done = () => work.delete(p);
    p.then(done, done);
    return p;
  };
  const viewPath = () => {
    const q = new URLSearchParams();
    if (sprintId) q.set('sprint', sprintId);
    if (limit !== 200) q.set('limit', String(limit));
    const s = q.toString();
    return `/boards/${boardId}/view${s ? `?${s}` : ''}`;
  };
  const cached = cache?.get(viewPath());
  if (cached) {
    snap = { ...snap, status: 'ready', model: fromView(cached.data) };
    etag = cached.etag;
  }

  function flash(ids) {
    const fresh = ids.filter((id) => !(own.has(id) && Date.now() - own.get(id) < OWN_MS));
    if (!fresh.length) return;
    emit({ flash: new Set([...snap.flash, ...fresh]) });
    const t = setTimeout(() => {
      flashTimers.delete(t);
      const next = new Set(snap.flash);
      fresh.forEach((id) => next.delete(id));
      emit({ flash: next });
    }, FLASH_MS);
    flashTimers.add(t);
  }

  /** Load the view, or revalidate it (304: nothing changed). Concurrent calls coalesce. */
  function load() {
    if (loading) {
      reloadAgain = true;
      return loading;
    }
    const still = samePerson();
    loading = track(
      (async () => {
        try {
          const res = await api.get(viewPath(), { full: true, headers: etag ? { 'If-None-Match': etag } : {} });
          if (res.notModified) return;
          etag = res.etag ?? null;
          if (cache && still()) remember(cache, viewPath(), { etag, data: res.data });
          emit({ status: 'ready', model: fromView(res.data), error: null });
        } catch (e) {
          if (e?.status === 404) emit({ status: 'missing', error: e });
          else if (e?.status === 422 && e.fieldErrors?.filter_oql) emit({ status: 'invalid', error: e });
          else if (!snap.model) emit({ status: 'error', error: e });
          else emit({ error: e });
        } finally {
          loading = null;
          if (reloadAgain && !destroyed) {
            reloadAgain = false;
            load();
          }
        }
      })(),
    );
    return loading;
  }

  async function loadMore(col, lane) {
    const key = cellKey(col, lane);
    const cell = snap.model?.cells.get(key);
    if (!cell?.next || snap.loading.has(key)) return;
    emit({ loading: new Set([...snap.loading, key]) });
    try {
      const q = new URLSearchParams({ cursor: cell.next });
      if (snap.model.lanes.length > 1) q.set('lane', lane);
      if (sprintId) q.set('sprint', sprintId);
      if (limit !== 200) q.set('limit', String(limit));
      const page = await track(api.get(`/boards/${boardId}/columns/${col}/cards?${q}`));
      setModel(appendPage(snap.model, col, lane, page));
    } finally {
      const next = new Set(snap.loading);
      next.delete(key);
      emit({ loading: next });
    }
  }

  // ------------------------------------------------------------- live events

  // Counts of cards this store doesn't hold come from the server: a small,
  // debounced `?limit=1` view (never during a drag).
  function reconcileSoon() {
    if (held) return void (recountPending = true);
    timers.clearTimeout(recountTimer);
    recountTimer = timers.setTimeout(() => {
      recountTimer = null;
      if (destroyed) return;
      const q = new URLSearchParams({ limit: '1' });
      if (sprintId) q.set('sprint', sprintId);
      track(
        api.get(`/boards/${boardId}/view?${q}`).then(
          (v) => snap.model && setModel(applyStats(snap.model, v)),
          () => {},
        ),
      );
    }, RECONCILE_MS);
  }

  function apply(ev) {
    const r = applyEvent(snap.model, ev);
    if (r.model !== snap.model) {
      setModel(r.model);
      if (ev.data?.id && ev.data.actor_id !== me) flash([ev.data.id]);
    }
    const fetch = snap.model.board.kind === 'scrum' && ev.data?.board_id !== boardId ? r.fetch.filter((k) => shownKey(k)) : r.fetch;
    fetch.forEach(fetchCard);
    if (r.reload) load();
    else if (r.reconcile) reconcileSoon();
  }

  const shownKey = (key) => [...snap.model.cells.values()].some((c) => c.cards.some((x) => x.key === key));
  const concerns = (ev, ids) => ids.has(ev.data?.id) || (ev.data?.ranks ?? []).some?.((r) => ids.has(r.id));

  /** A live event from the hub (or `{ kind: 'resync' }`). */
  function handle(ev) {
    if (!snap.model) return;
    if (ev.kind === 'resync') return void load();
    if (held) return void queue.push(ev);
    if (inflight.size && concerns(ev, inflight)) return void deferred.push(ev);
    apply(ev);
  }

  function fetchCard(key) {
    if (fetching.has(key)) return;
    fetching.add(key);
    track(
      (async () => {
        try {
          const issue = await api.get(`/issues/${encodeURIComponent(key)}`);
          const prev = findCard(snap.model, issue.id);
          const card = { ...cardFromIssue(issue), sprint_id: prev?.sprint_id ?? null };
          const scope = inScope(snap.model, card);
          if (scope === null) return void load();
          if (!scope) return setModel(removeCard(snap.model, card.id));
          // A card we didn't hold may already be in the counts: show it, let the server recount.
          const r = settleCard(snap.model, card, { count: !!prev });
          setModel(r.model);
          if (r.reload) load();
        } catch (e) {
          if (e?.status === 404) {
            const gone = [...snap.model.cells.values()].flatMap((c) => c.cards).find((c) => c.key === key);
            if (gone) setModel(removeCard(snap.model, gone.id));
          }
        } finally {
          fetching.delete(key);
        }
      })(),
    );
  }

  /** Pause live updates (a drag started). */
  function hold() {
    held = true;
  }
  /** Resume live updates and apply what arrived meanwhile. */
  function release() {
    held = false;
    if (recountPending) {
      recountPending = false;
      reconcileSoon();
    }
    const pending = queue;
    queue = [];
    pending.forEach(handle);
  }

  // ------------------------------------------------------------------ moves

  /**
   * Move cards (in this order) to a drop target. `index` counts positions in
   * the target cell without the moving cards.
   * `wipWarning` is the server's structured soft-WIP warning (`wip_warning`) of the last move that took a column over its limit.
   * @returns {Promise<{ ok: boolean, moved: string[], failed: string[], wip?: any, message?: string, warning?: string, wipWarning?: any }>}
   */
  async function move(ids, target, { override = false } = {}) {
    const m0 = snap.model;
    const cards = ids.map((id) => findCard(m0, id)).filter(Boolean);
    const origin = new Map(cards.map((c) => [c.id, cellOf(m0, c.id)]));
    const keys = cards.map((c) => c.key);
    const tKey = cellKey(target.col, target.lane);
    const cell = m0.cells.get(tKey);
    const rest = (cell?.cards ?? []).filter((c) => !ids.includes(c.id));
    const index = Math.min(target.index ?? rest.length, rest.length);
    const after = [...rest.slice(0, index), ...cards, ...rest.slice(index)].map((c) => c.id);
    if (!cards.length || (cell && after.join() === cell.cards.map((c) => c.id).join())) return { ok: true, moved: [], failed: [] };

    // Show the result at once.
    let m = m0;
    cards.forEach((c) => (m = removeCard(m, c.id)));
    cards.forEach((c, i) => (m = placeCard(m, c, { col: target.col, lane: target.lane, index: index + i })));
    setModel(m);
    const near = neighbours(m0, { ...target, index }, ids);
    const place = near.after ? { after: near.after } : near.before ? { before: near.before } : {};
    ids.forEach((id) => {
      inflight.add(id);
      own.set(id, Date.now());
    });

    const sameCell = cards.every((c) => {
      const o = origin.get(c.id);
      return o.col === target.col && o.lane === target.lane;
    });
    const done = [];
    let warning = null;
    let wipWarning = null;
    try {
      if (sameCell) {
        const ranks = await track(api.post(`/boards/${boardId}/rank`, { issues: keys, ...place }));
        let next = snap.model;
        for (const { id, rank } of ranks) {
          const at = cellOf(next, id);
          if (at) next = applyMoved(next, { card: { ...findCard(next, id), rank }, columns: [] });
        }
        setModel(next);
        done.push(...keys);
      } else {
        for (const [i, c] of cards.entries()) {
          const body = { issue: c.key, to_column: target.col, ...(i === 0 ? place : { after: keys[i - 1] }) };
          if (m0.board.swimlanes !== 'none') body.to_lane = target.lane;
          if (sprintId) body.sprint = sprintId;
          if (override) body.override = true;
          const res = await track(api.post(`/boards/${boardId}/move`, body));
          setModel(applyMoved(snap.model, res));
          if (res.warning) warning = res.warning;
          if (res.wip_warning) wipWarning = res.wip_warning;
          done.push(c.key);
        }
      }
      return { ok: true, moved: done, failed: [], warning, wipWarning };
    } catch (e) {
      const failed = cards.filter((c) => !done.includes(c.key));
      rollback(failed, origin);
      return {
        ok: false,
        moved: done,
        failed: failed.map((c) => c.key),
        wip: e?.status === 409 && e.problem?.type === 'wip_limit' ? e.problem.wip : null,
        message: failureText(e),
        error: e,
        warning,
        wipWarning,
      };
    } finally {
      ids.forEach((id) => inflight.delete(id));
      const pending = deferred.filter((ev) => !concerns(ev, inflight));
      deferred = deferred.filter((ev) => concerns(ev, inflight));
      pending.forEach(handle);
    }
  }

  // Put cards back where they were, in their original order.
  function rollback(cards, origin) {
    let m = snap.model;
    cards.forEach((c) => (m = removeCard(m, c.id)));
    const back = [...cards].sort((a, b) => origin.get(a.id).index - origin.get(b.id).index);
    back.forEach((c) => {
      const o = origin.get(c.id);
      m = placeCard(m, c, { col: o.col, lane: o.lane, index: o.index });
    });
    setModel(m);
  }

  return {
    load,
    loadMore,
    move,
    handle,
    hold,
    release,
    /** Resolves once loads, moves and card fetches started so far are done. */
    async settled() {
      while (work.size) await Promise.allSettled([...work]);
    },
    get snapshot() {
      return snap;
    },
    destroy() {
      destroyed = true;
      timers.clearTimeout(recountTimer);
      flashTimers.forEach(clearTimeout);
    },
  };
}

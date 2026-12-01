// A scrum board's backlog: the open sprints (with all their issues), then
// the backlog itself (paged). Issues move between them by drag and drop or
// keyboard: optimistic, rolled back on refusal. Changes made elsewhere
// reload it (debounced, never during a drag or a move in flight).

import { cellKey } from './model.js';
import { failureText } from './store.js';

export const BACKLOG = 'backlog';
const RELOAD_MS = 400;
const RELEVANT = /^(sprint\.|board\.|issue\.|issues\.reranked|resync)/;

/** Story points of cards (unestimated count as 0). */
export const listPoints = (cards) => cards.reduce((n, c) => n + (Number(c.estimate) || 0), 0);

/** The lists as a one-column board model, so keyboard moves work the same way. */
export function asBoardModel(lists) {
  return {
    columns: [{ id: 'all', name: '', status_ids: [] }],
    lanes: lists.map((l) => ({ id: l.id, label: l.sprint?.name ?? 'Backlog' })),
    cells: new Map(lists.map((l) => [cellKey('all', l.id), { col: 'all', lane: l.id, cards: l.cards }])),
  };
}

function toLists(data) {
  const sprints = data.sprints.map(({ sprint, cards }) => ({ id: sprint.id, sprint, cards, count: cards.length, points: listPoints(cards) }));
  const b = data.backlog;
  return [...sprints, { id: BACKLOG, sprint: null, cards: b.items, count: b.total, total: b.total, points: b.points, next: b.next_cursor ?? null }];
}

/**
 * @param {{ api: any, boardId: string, onChange: (snap: any) => void, timers?: { setTimeout: Function, clearTimeout: Function } }} opts
 */
export function createBacklogStore({ api, boardId, onChange, timers = globalThis }) {
  let snap = { status: 'loading', lists: [], lookups: {}, filterApplied: true, error: null, loadingMore: false };
  let held = false;
  let busy = 0;
  let dirty = false;
  let timer = null;
  let destroyed = false;

  const emit = (patch) => {
    if (destroyed) return;
    snap = { ...snap, ...patch };
    onChange(snap);
  };

  async function load() {
    try {
      const data = await api.get(`/boards/${boardId}/backlog`);
      emit({ status: 'ready', lists: toLists(data), lookups: data.lookups ?? {}, filterApplied: data.filter_applied !== false, error: null });
    } catch (e) {
      emit(snap.lists.length ? { error: e } : { status: e?.status === 404 ? 'missing' : 'error', error: e });
    }
  }

  async function loadMore() {
    const b = snap.lists.at(-1);
    if (!b?.next || snap.loadingMore) return;
    emit({ loadingMore: true });
    try {
      const data = await api.get(`/boards/${boardId}/backlog?cursor=${encodeURIComponent(b.next)}`);
      const seen = new Set(b.cards.map((c) => c.id));
      const more = data.backlog.items.filter((c) => !seen.has(c.id));
      const lists = snap.lists.map((l) => (l.id === BACKLOG ? { ...l, cards: [...l.cards, ...more], next: data.backlog.next_cursor ?? null } : l));
      const lookups = { ...snap.lookups };
      for (const [k, v] of Object.entries(data.lookups ?? {})) lookups[k] = { ...(lookups[k] ?? {}), ...v };
      emit({ lists, lookups });
    } finally {
      emit({ loadingMore: false });
    }
  }

  // ------------------------------------------------------------- reloading

  function reloadSoon() {
    if (held || busy) return void (dirty = true);
    timers.clearTimeout(timer);
    timer = timers.setTimeout(() => {
      timer = null;
      if (!destroyed) load();
    }, RELOAD_MS);
  }
  function maybeReload() {
    if (dirty && !held && !busy) {
      dirty = false;
      reloadSoon();
    }
  }

  // ------------------------------------------------------------------ moves

  const findCard = (lists, id) => {
    for (const l of lists) {
      const i = l.cards.findIndex((c) => c.id === id);
      if (i >= 0) return { list: l.id, index: i, card: l.cards[i] };
    }
    return null;
  };

  /** Recount a list after its cards changed (`delta`: cards in minus out, for the paged backlog). */
  function recount(l, cards, delta) {
    if (l.id !== BACKLOG) return { ...l, cards, count: cards.length, points: listPoints(cards) };
    return { ...l, cards, total: l.total + delta, count: l.count + delta, points: l.points + listPoints(cards) - listPoints(l.cards) };
  }

  function arrange(lists, cards, target, index) {
    const ids = new Set(cards.map((c) => c.id));
    return lists.map((l) => {
      const kept = l.cards.filter((c) => !ids.has(c.id));
      const arrivals = l.id === target ? cards.length : 0;
      const next = l.id === target ? [...kept.slice(0, index), ...cards.map((c) => ({ ...c, sprint_id: target === BACKLOG ? null : target })), ...kept.slice(index)] : kept;
      const departures = l.cards.length - kept.length;
      return next === l.cards || (arrivals === 0 && departures === 0) ? l : recount(l, next, arrivals - departures);
    });
  }

  /**
   * Move issues (in this order) to a list at `index` (counted without them).
   * @returns {Promise<{ ok: boolean, needsForce?: string, message?: string, error?: any }>}
   */
  async function move(ids, { list: target, index }, { force = false } = {}) {
    const before = snap.lists;
    const found = ids.map((id) => findCard(before, id)).filter(Boolean);
    if (!found.length) return { ok: true };
    const cards = found.map((f) => f.card);
    const keys = cards.map((c) => c.key);
    const dest = before.find((l) => l.id === target);
    const rest = dest.cards.filter((c) => !ids.includes(c.id));
    const at = Math.min(index, rest.length);
    const order = [...rest.slice(0, at), ...cards, ...rest.slice(at)].map((c) => c.id).join();
    if (order === dest.cards.map((c) => c.id).join()) return { ok: true };
    const place = rest[at - 1] ? { after: rest[at - 1].key } : rest[at] ? { before: rest[at].key } : {};

    emit({ lists: arrange(before, cards, target, at) });
    busy++;
    try {
      const sources = [...new Set(found.map((f) => f.list))];
      if (sources.length === 1 && sources[0] === target) {
        await api.post(`/boards/${boardId}/rank`, { issues: keys, ...place });
      } else if (target !== BACKLOG) {
        await api.post(`/sprints/${target}/issues`, { issues: keys, ...place, ...(force ? { force: true } : {}) });
      } else {
        for (const s of sources.filter((s) => s !== BACKLOG)) {
          await api.post(`/sprints/${s}/issues/remove`, { issues: found.filter((f) => f.list === s).map((f) => f.card.key) });
        }
        if (place.after || place.before) await api.post(`/boards/${boardId}/rank`, { issues: keys, ...place });
      }
      return { ok: true };
    } catch (e) {
      emit({ lists: before });
      dirty = true; // a partly applied move: get the truth
      const detail = e?.problem?.detail ?? '';
      if (e?.status === 409 && /"force"/.test(detail)) return { ok: false, needsForce: detail.replace(/;? ?pass "force": true to move it/, '').trim(), error: e };
      return { ok: false, message: failureText(e), error: e };
    } finally {
      busy--;
      maybeReload();
    }
  }

  return {
    load,
    loadMore,
    move,
    /** A live event from the hub: reload (debounced) if it may concern the backlog. */
    handle(ev) {
      if (RELEVANT.test(ev.kind)) reloadSoon();
    },
    hold() {
      held = true;
    },
    release() {
      held = false;
      maybeReload();
    },
    get snapshot() {
      return snap;
    },
    destroy() {
      destroyed = true;
      timers.clearTimeout(timer);
    },
  };
}

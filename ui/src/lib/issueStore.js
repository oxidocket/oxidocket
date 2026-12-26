// SPDX-License-Identifier: MPL-2.0

// The client's single copy of each issue, shared by lists, the detail view
// and boards, so an edit anywhere shows everywhere at once.
//
// Each entry holds the last server copy plus an ordered list of pending
// optimistic patches; what screens show is the server copy with the patches
// laid over it. A failed edit removes only its own patch, so it can't clobber
// a live update that arrived meanwhile, and a confirmed edit swaps its patch
// for the server's answer.
//
// Framework-free: Svelte screens subscribe and copy views into their state.
import { stripBidi } from './text.js';

/** Fields that the copies in lists do not have. */
const ONLY_ALONE = ['description', 'attachments', 'attachments_complete'];

/** Summaries display as written: no invisible bidi controls (lib/text.js). */
function clean(issue) {
  const summary = stripBidi(issue.summary);
  const parent = issue.parent && { ...issue.parent, summary: stripBidi(issue.parent.summary) };
  return summary === issue.summary && parent?.summary === issue.parent?.summary ? issue : { ...issue, summary, parent };
}

/**
 * @param {{ api: { get: Function, patch: Function }, now?: () => number }} deps
 */
export function createIssueStore({ api, now = () => Date.now() }) {
  /** @type {Map<string, { server: any, pending: Array<{ id: number, patch: any }> }>} */
  const entries = new Map();
  /** key -> id */
  const keys = new Map();
  const listeners = new Set();
  /** key -> the latest fetch: when it started and its promise */
  const fetches = new Map();
  let seq = 0;

  const idOf = (ref) => (entries.has(ref) ? ref : keys.get(String(ref).toUpperCase()));

  function view(entry) {
    if (!entry) return undefined;
    if (!entry.pending.length) return entry.server;
    return Object.assign({}, entry.server, ...entry.pending.map((p) => p.patch));
  }

  function emit(id) {
    const v = view(entries.get(id)) ?? null;
    for (const fn of listeners) fn(id, v);
  }

  /** Store a server copy. Slim list copies keep a known description, and what is known of its files, if the issue hasn't changed since. */
  function put(raw) {
    if (!raw?.id) return raw;
    const issue = clean(raw);
    const prev = entries.get(issue.id);
    let server = issue;
    if (prev?.server.updated_at === issue.updated_at) {
      const kept = ONLY_ALONE.filter((field) => !(field in issue) && field in prev.server);
      server = { ...issue, ...Object.fromEntries(kept.map((field) => [field, prev.server[field]])) };
    }
    // Ignore copies older than what we have (a slow response racing a live refresh).
    if (prev && prev.server.updated_at > server.updated_at) return view(prev);
    if (prev?.server.key && prev.server.key !== server.key) keys.delete(prev.server.key);
    keys.set(server.key, server.id);
    entries.set(server.id, { server, pending: prev?.pending ?? [] });
    emit(server.id);
    return view(entries.get(server.id));
  }

  /** Apply server-side changes learned from an event (e.g. respaced ranks) without a fetch. */
  function merge(ref, fields) {
    const id = idOf(ref);
    const e = id && entries.get(id);
    if (!e) return;
    e.server = { ...e.server, ...fields };
    emit(id);
  }

  function remove(ref) {
    const id = idOf(ref);
    const e = id && entries.get(id);
    if (!e) return;
    entries.delete(id);
    keys.delete(e.server.key);
    for (const fn of listeners) fn(id, null);
  }

  /**
   * Fetch the full issue. Callers reacting to a live event pass `since`: the
   * time the event arrived. A fetch that started at or after it already
   * includes the change and is shared (so the list and the open issue cost
   * one GET); an older one may not, so a new fetch starts. Without `since`,
   * a fetch in flight is joined.
   * @param {string} ref @param {{ since?: number }} [opts]
   */
  function refresh(ref, { since } = {}) {
    const k = String(ref).toUpperCase();
    const last = fetches.get(k);
    if (last && (since === undefined ? last.inflight : last.started >= since)) return last.promise;
    const f = { started: now(), inflight: true, promise: null };
    f.promise = api
      .get(`/issues/${encodeURIComponent(ref)}`)
      .then(put)
      .finally(() => (f.inflight = false));
    fetches.set(k, f);
    return f.promise;
  }

  /**
   * The issue with its description. Copies from lists have none, so whoever edits it
   * asks here first: an unknown text is not an empty one.
   * @param {string} ref
   */
  async function full(ref) {
    // A copy without the text can arrive once more while we ask.
    for (let tries = 0; tries < 3; tries++) {
      const issue = view(entries.get(idOf(ref)));
      if (issue && issue.description !== undefined) return issue;
      await refresh(ref, { since: now() });
    }
    const issue = view(entries.get(idOf(ref)));
    if (issue?.description === undefined) throw new Error('The description did not load.');
    return issue;
  }

  /**
   * Optimistically apply `optimistic` (fields as the API returns them), send
   * `changes` (the PATCH body), and reconcile. Rejects with the API error
   * after rolling back only this edit.
   * @param {string} ref issue id or key
   * @param {any} changes
   * @param {any} [optimistic]
   */
  async function update(ref, changes, optimistic = {}) {
    const key = entries.get(idOf(ref))?.server.key ?? ref;
    const release = stage(ref, optimistic);
    try {
      const fresh = await api.patch(`/issues/${encodeURIComponent(key)}`, changes);
      release({ silent: true });
      return put(fresh);
    } catch (err) {
      release();
      throw err;
    }
  }

  /**
   * Lay an optimistic patch over an issue until the returned release is
   * called (for requests other than a single PATCH, like bulk updates).
   * Release with `{ silent: true }` when a fresh server copy follows at once.
   */
  function stage(ref, patch) {
    const id = idOf(ref);
    const entry = id && entries.get(id);
    if (!entry) return () => {};
    const patchId = ++seq;
    entry.pending.push({ id: patchId, patch });
    emit(id);
    return ({ silent = false } = {}) => {
      const e = entries.get(id);
      if (!e) return;
      e.pending = e.pending.filter((p) => p.id !== patchId);
      if (!silent) emit(id);
    };
  }

  return {
    get: (ref) => view(entries.get(idOf(ref))),
    put,
    putMany: (list) => list.map(put),
    merge,
    remove,
    refresh,
    full,
    update,
    stage,
    /** @param {(id: string, view: any|null) => void} fn */
    subscribe(fn) {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    /** Has unconfirmed local edits (keep it on screen even if it no longer matches a filter). */
    isPending: (ref) => !!entries.get(idOf(ref))?.pending.length,
    /** Labels on the issues we know about, most used first (for label pickers). */
    /** The loaded issues that `fits`. */
    known: (fits) => [...entries.values()].map(view).filter(fits),
    knownLabels() {
      const counts = new Map();
      for (const { server } of entries.values()) for (const l of server.labels ?? []) counts.set(l, (counts.get(l) ?? 0) + 1);
      return [...counts].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).map(([l]) => l);
    },
    /** Forget all, also that something is still on its way (its answer does not come: lib/api.js). */
    clear() {
      entries.clear();
      keys.clear();
      fetches.clear();
    },
  };
}

// SPDX-License-Identifier: MPL-2.0

// The page tree of a project: loaded once, shared by the sidebar, the outline
// and the palette, and kept fresh over SSE while a screen follows it. Changes
// show at once, roll back when the server refuses them and can be undone.
import { api } from '../lib/api.js';
import { onForget } from '../lib/forget.js';
import { makeShared } from '../lib/shared.svelte.js';
import { createRetry } from '../lib/retry.js';
import { stripBidi } from '../lib/text.js';
import { applyEvent, applyMove, asMove, buildTree, expandTo, placeOf, samePlace, subtreeOf } from '../lib/pages/tree.js';
import { errorText, failToast } from './issues.svelte.js';
import { live, liveState } from './live.svelte.js';
import { projects } from './projects.svelte.js';
import { spaces, spaceInText } from './spaces.svelte.js';
import { saved } from './toasts.svelte.js';

const OPEN_KEY = 'oxidocket.pages.open.';
/** Remember at most this many open branches per project. */
const MAX_OPEN = 1000;
/** Fetch up to this many changed pages one by one; beyond, the whole tree. */
const FEW = 3;
/** A tree loaded this long ago (ms), with nobody following since, may be out of date. */
const OLD = 2000;
/** Events come in bursts: wait this long (ms) before fetching what they changed. */
const SETTLE = 60;

function readOpen(ref) {
  try {
    const ids = JSON.parse(localStorage.getItem(OPEN_KEY + ref) ?? '[]');
    return new Set(Array.isArray(ids) ? ids : []);
  } catch {
    return new Set();
  }
}

/** What pages can move between, by `ref`: its name, and whether pages may leave it again. */
function homeCalled(ref) {
  const project = projects.items.find((p) => p.key === ref);
  if (project) return { name: project.name, admin: project.my_role === 'admin', space: false };
  const space = spaces.items.find((s) => s.id === ref);
  return space ? { name: spaceInText(space), admin: space.my_role === 'admin', space: true } : { name: ref, admin: false, space: false };
}

const clean = ({ id, short_id, parent_id, title, slug, rank, updated_at }) => ({ id, short_id, parent_id, title: stripBidi(title), slug, rank, updated_at });

class PageTree {
  /** The project as the API takes it: its key, or its id for a personal space. */
  ref;
  nodes = $state.raw([]);
  tree = $state.raw(buildTree([]));
  /** @type {'idle'|'loading'|'ready'|'off'|'missing'|'error'} */
  status = $state('idle');
  error = $state('');
  /** What is shown may be out of date: asking again keeps failing. */
  stale = $state(false);
  /** The open branches. @type {Set<string>} */
  expanded = $state.raw(new Set());

  #loading = null;
  #stale = false;
  #loadedAt = 0;
  #followers = 0;
  #unsubscribe = null;
  #dirty = new Map();
  #timer = null;
  #writes = Promise.resolve();
  #retry = createRetry(() => this.load({ force: true }), (on) => (this.stale = on));

  constructor(ref) {
    this.ref = ref;
    this.expanded = readOpen(ref);
  }

  #show(nodes) {
    this.nodes = nodes;
    this.tree = buildTree(nodes);
  }
  #patch(id, changes) {
    this.#show(this.nodes.map((n) => (n.id === id ? { ...n, ...changes } : n)));
  }

  load({ force = false } = {}) {
    if (this.#loading) {
      this.#stale ||= force;
      return this.#loading;
    }
    if (this.status === 'ready' && !force) return Promise.resolve();
    if (this.status !== 'ready') this.status = 'loading';
    this.#stale = false;
    this.#loading = api
      .get(`/projects/${encodeURIComponent(this.ref)}/pages`)
      .then((nodes) => {
        this.#show(nodes.map(clean));
        this.#loadedAt = Date.now();
        this.status = 'ready';
        this.error = '';
        this.#retry.worked();
      })
      .catch((e) => {
        // Signed out, or offline for a moment: keep what we have.
        if (this.status === 'ready' && e?.status !== 404) return void this.#retry.failed(e);
        this.#retry.worked();
        this.status = e?.status === 404 ? (e.problem?.type === 'pages_disabled' ? 'off' : 'missing') : 'error';
        this.error = e?.message ?? '';
        this.#show([]);
      })
      .finally(() => {
        this.#loading = null;
        // Something changed while the answer was on its way.
        if (this.#stale) this.load({ force: true });
      });
    return this.#loading;
  }

  // ---- Open branches ----

  #open(expanded) {
    this.expanded = expanded;
    try {
      localStorage.setItem(OPEN_KEY + this.ref, JSON.stringify([...expanded].slice(-MAX_OPEN)));
    } catch {
      /* not remembered */
    }
  }
  toggle(id, open = !this.expanded.has(id)) {
    const next = new Set(this.expanded);
    if (open) next.add(id);
    else next.delete(id);
    this.#open(next);
  }
  /** Open every branch above a page. */
  reveal(id) {
    if (this.tree.byId.has(id)) this.#open(expandTo(this.tree, this.expanded, id));
  }
  /**
   * What we showed was refused: take back `mine`, where it still stands. Others
   * may have changed the page meanwhile, and of two changes in a row the first
   * may be refused, so the server has the last word.
   */
  #takeBack(id, mine, before) {
    const now = this.tree.byId.get(id);
    if (now && Object.keys(mine).every((k) => now[k] === mine[k])) this.#patch(id, before);
    this.load({ force: true });
  }
  expandAll() {
    this.#open(new Set([...this.tree.below.keys()].filter((id) => id !== null)));
  }
  collapseAll() {
    this.#open(new Set());
  }

  // ---- Live ----

  /** Follow changes while a screen shows the tree. @param {string} projectId */
  follow(projectId) {
    if (this.#followers++ === 0) {
      if (this.status === 'ready' && Date.now() - this.#loadedAt > OLD) this.load({ force: true });
      this.#unsubscribe = live.subscribe([`project:${projectId}`], (ev) => this.#receive(ev));
    }
    return () => {
      if (--this.#followers > 0) return;
      this.#retry.stop();
      this.#unsubscribe?.();
      this.#unsubscribe = null;
    };
  }

  #receive(ev) {
    if (ev.kind === 'revoked' || ev.kind === 'project.updated') return void this.load({ force: true });
    const { nodes, fetch } = applyEvent(this.nodes, ev);
    if (nodes !== this.nodes) this.#show(nodes);
    if (this.#loading && (nodes !== this.nodes || fetch.length || ev.kind.startsWith('page.'))) this.#stale = true;
    if (fetch === 'all') this.#dirty.set('all', null);
    else for (const id of fetch) this.#dirty.set(id, 'rank' in ev.data ? { parent_id: ev.data.parent_id, rank: ev.data.rank } : (this.#dirty.get(id) ?? null));
    if (this.#dirty.size) this.#timer ??= setTimeout(() => this.#refresh(), SETTLE);
  }

  async #refresh() {
    const dirty = this.#dirty;
    this.#dirty = new Map();
    this.#timer = null;
    if (dirty.has('all') || dirty.size > FEW) return this.load({ force: true });
    let failure = null;
    await Promise.all(
      [...dirty].map(async ([id, place]) => {
        try {
          const page = await api.get(`/pages/${id}`);
          const known = this.tree.byId.get(id);
          if (known) this.#patch(id, { ...clean(page), parent_id: known.parent_id, rank: known.rank });
          else if (place) this.#show([...this.nodes, { ...clean(page), ...place }]);
          else this.load({ force: true });
        } catch (e) {
          if (e?.status === 404) this.#show(this.nodes.filter((n) => n.id !== id));
          else failure = e;
        }
      }),
    );
    if (failure) this.#retry.failed(failure);
  }

  /** Events bring the new ranks; without a connection, ask. */
  #settle() {
    if (liveState.status !== 'live') this.load({ force: true });
  }

  // ---- Changes. Each says how it went in a toast and resolves to whether it worked.
  // A dialog passes `tell` to say itself why a move failed: a toast would sit behind it. ----

  /** One after the other: a quick second move builds on the first. */
  #write(run) {
    const done = this.#writes.then(run);
    this.#writes = done.catch(() => {});
    return done;
  }

  async #place(id, place) {
    const before = this.tree.byId.get(id);
    const body = asMove(this.tree, id, place);
    this.#show(applyMove(this.nodes, this.tree, id, place));
    const at = ({ parent_id, rank }) => ({ parent_id, rank });
    const mine = at(this.tree.byId.get(id));
    try {
      await this.#write(() => api.post(`/pages/${id}/move`, body));
      this.#settle();
    } catch (e) {
      this.#takeBack(id, mine, at(before));
      throw e;
    }
  }

  /** @param {string} id @param {import('../lib/pages/tree.js').Place} place @param {(why: string) => void} [tell] */
  async move(id, place, tell) {
    const node = this.tree.byId.get(id);
    const from = node && placeOf(this.tree, id);
    if (!node || samePlace(from, place)) return true;
    if (place.parent) this.toggle(place.parent, true);
    try {
      await this.#place(id, place);
    } catch (e) {
      if (tell) tell(errorText(e));
      else failToast(`${node.title} wasn't moved`, e, () => this.move(id, place));
      return false;
    }
    saved(node.title, { verb: 'moved', undo: () => this.#place(id, from) });
    return true;
  }

  /** Move a page, with all below it, to another project or space (its `ref`). That takes
   * an admin of this one and a member of the other; so does the way back. */
  async moveAway(id, project, parentId, tell) {
    const node = this.tree.byId.get(id);
    const [from, to] = [homeCalled(this.ref), homeCalled(project)];
    const back = { project: this.ref, ...asMove(this.tree, id, placeOf(this.tree, id)) };
    try {
      await this.#write(() => api.post(`/pages/${id}/move`, { project, parent_id: parentId }));
    } catch (e) {
      tell(e?.status === 403 ? `This takes ${from.space ? 'the owner' : 'an admin'} of ${from.space ? from.name : this.ref} who ${to.space || from.space ? 'can also write in' : 'is also a member of'} ${to.name}.` : errorText(e));
      return false;
    }
    const gone = subtreeOf(this.tree, id);
    this.#show(this.nodes.filter((n) => !gone.has(n.id)));
    const undo = async () => {
      await api.post(`/pages/${id}/move`, back);
      await this.load({ force: true });
    };
    saved(node.title, { verb: `moved to ${to.name}`, undo: to.admin ? undo : undefined });
    return true;
  }

  async #retitle(id, title, version) {
    const before = this.tree.byId.get(id)?.title;
    const mine = { title: stripBidi(title) };
    this.#patch(id, mine);
    try {
      // The tree does not say which version a page has.
      const at = version ?? (await api.get(`/pages/${id}`)).version;
      const page = await api.patch(`/pages/${id}`, { version: at, title });
      this.#patch(id, { title: stripBidi(page.title), slug: page.slug });
      return page;
    } catch (e) {
      this.#takeBack(id, mine, { title: before });
      throw e;
    }
  }

  async rename(id, title) {
    const old = this.tree.byId.get(id)?.title;
    if (old === undefined || !title.trim() || title.trim() === old) return true;
    try {
      const page = await this.#retitle(id, title.trim());
      saved(page.title, { verb: 'renamed', undo: () => this.#retitle(id, old, page.version) });
      return true;
    } catch (e) {
      failToast(`${old} wasn't renamed`, e, () => this.rename(id, title));
      return false;
    }
  }

  /** `known`: its title, for a page the tree has not loaded yet. */
  async trash(id, known = 'The page') {
    const title = this.tree.byId.get(id)?.title ?? known;
    const gone = subtreeOf(this.tree, id);
    const taken = this.nodes.filter((n) => gone.has(n.id));
    this.#show(this.nodes.filter((n) => !gone.has(n.id)));
    try {
      await api.delete(`/pages/${id}`);
    } catch (e) {
      // What changed in the others meanwhile stays; what changed in these, the server knows.
      this.#show([...this.nodes, ...taken.filter((n) => !this.tree.byId.has(n.id))]);
      this.load({ force: true });
      failToast(`${title} wasn't moved to trash`, e, () => this.trash(id));
      return false;
    }
    const along = gone.size - 1;
    const detail = along ? (along === 1 ? 'The page below it went along.' : `The ${along} pages below it went along.`) : '';
    const undo = async () => {
      await api.post(`/pages/${id}/restore`);
      await this.load({ force: true });
    };
    saved(title, { verb: 'moved to trash', detail, undo });
    return true;
  }
}

const cache = new Map();

/** The shared tree of a project (its key, or the id of a personal space). Call `.load()`. */
export function pageTree(ref) {
  if (!cache.has(ref)) cache.set(ref, makeShared(() => new PageTree(ref)));
  return cache.get(ref);
}

export const resetPageTrees = onForget(() => cache.clear());

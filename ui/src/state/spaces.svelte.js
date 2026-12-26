// SPDX-License-Identifier: MPL-2.0

// Personal spaces: your own, those that people shared with you, and the one
// on the screen. Page screens use a `SpaceMeta` as they use the `ProjectMeta`
// of a project (pages/home.svelte.js).
import { api } from '../lib/api.js';
import { makeShared } from '../lib/shared.svelte.js';
import { writesPaused } from './instance.svelte.js';
import { live } from './live.svelte.js';
import { session } from './session.svelte.js';

export const isMine = (space) => !!space?.owner && space.owner.id === session.user?.id;
/** What a space is called where it stands alone, as on a button. */
export const spaceTitle = (space) => (isMine(space) ? 'My space' : `${space.name}’s space`);
/** And within a sentence. */
export const spaceInText = (space) => (isMine(space) ? 'your space' : `${space.name}’s space`);

// ---- Your own and those shared with you ----

export const spaces = $state({
  /** Newest first. @type {any[]} */ items: [],
  /** @type {'idle'|'loading'|'ready'|'error'} */ status: 'idle',
});
export const mySpace = () => spaces.items.find(isMine) ?? null;
export const sharedSpaces = () => spaces.items.filter((s) => !isMine(s));

let inflight = null;
let again = false;
let person = 0;
export function loadSpaces({ force = false } = {}) {
  if (inflight) {
    again ||= force;
    return inflight;
  }
  if (spaces.status === 'ready' && !force) return Promise.resolve();
  if (spaces.status !== 'ready') spaces.status = 'loading';
  again = false;
  const mine = person;
  inflight = api
    .list('/spaces?shared_with=me&own=true&limit=100')
    .then((items) => {
      if (mine === person) Object.assign(spaces, { items, status: 'ready' });
    })
    .catch(() => {
      if (mine === person && spaces.status !== 'ready') spaces.status = 'error';
    })
    .finally(() => {
      if (mine !== person) return;
      inflight = null;
      if (again) loadSpaces({ force: true });
    });
  return inflight;
}

/** Keep the list fresh while the shell shows it. */
export function followSpaces(userId) {
  return live.subscribe([`user:${userId}`], (ev) => ['space.updated', 'resync'].includes(ev.kind) && loadSpaces({ force: true }));
}

/** A space as the server just returned it, changed or new. */
export function adoptSpace(space) {
  const known = spaces.items.some((s) => s.id === space.id);
  if (known) spaces.items = spaces.items.map((s) => (s.id === space.id ? space : s));
  else if (isMine(space) || space.shared_with_me) spaces.items = [space, ...spaces.items];
  spaceMeta(space.name).adopt(space);
}

// ---- One space ----

const READ_ONLY = {
  switched_off: 'Personal spaces are switched off here. You can still read yours, and nobody else can.',
  no_owner: 'Its owner’s account is not active, so nobody can change it for now.',
};

class SpaceMeta {
  /** As asked for: any case, and perhaps an old name. */
  name;
  space = $state.raw(null);
  /** Whom it is shared with; only its owner gets to know. */
  members = $state.raw([]);
  /** Without it, an empty list does not mean that it is shared with nobody. */
  membersKnown = $state(false);
  membersFailed = $state(false);
  /** @type {'idle'|'loading'|'ready'|'missing'|'error'} */
  status = $state('idle');
  error = $state('');
  /** An administrator's hour in it is over. */
  over = $state(false);

  // Getters, not $derived: see ProjectMeta.
  get key() {
    return this.space?.id ?? null;
  }
  get project() {
    return this.space && { id: this.space.id, name: spaceTitle(this.space), visibility: this.space.visibility };
  }
  get pagesOn() {
    return true;
  }
  get isAdmin() {
    return this.space?.my_role === 'admin';
  }
  get canContribute() {
    return !!this.space && !this.space.read_only && ['member', 'admin'].includes(this.space.my_role);
  }
  get canEdit() {
    return this.canContribute && !writesPaused();
  }
  /** Why you can only read it. */
  get readOnly() {
    if (!this.space || this.canContribute) return '';
    return READ_ONLY[this.space.read_only] ?? (this.space.access_expires_at ? 'You are reading this as an administrator, and can’t change it.' : 'You can read these pages but not change them.');
  }

  #loading = null;
  #followers = 0;
  #unsubscribe = null;

  constructor(name) {
    this.name = name;
  }

  adopt(space) {
    this.space = space;
    this.status = 'ready';
    this.error = '';
    this.over = false;
    if (this.#followers && !this.#unsubscribe) this.#subscribe();
  }

  load({ force = false } = {}) {
    if (this.#loading) return this.#loading;
    if (this.status === 'ready' && (this.membersKnown || !this.isAdmin) && !force) return Promise.resolve();
    if (this.status !== 'ready') this.status = 'loading';
    this.#loading = this.#fetch()
      .then(async (space) => {
        this.adopt(space);
        if (this.isAdmin) await this.reloadMembers().catch(() => (this.membersFailed = !this.membersKnown));
        else Object.assign(this, { members: [], membersKnown: false });
      })
      .catch((e) => {
        // Signed out or offline for a moment: keep what we have.
        if (this.status === 'ready' && e?.status !== 404) return;
        if (e?.status === 404 && this.space) loadSpaces({ force: true });
        this.over = !!this.space?.access_expires_at;
        this.status = e?.status === 404 ? 'missing' : 'error';
        this.error = e?.message ?? '';
        if (e?.status === 404) this.space = null;
      })
      .finally(() => (this.#loading = null));
    return this.#loading;
  }

  async #fetch() {
    try {
      return await api.get(`/spaces/${encodeURIComponent(this.name)}`);
    } catch (e) {
      // Renamed while it was on the screen: find it by its id.
      const found = e?.status === 404 && this.space && (await api.list('/spaces?own=true&limit=100')).find((s) => s.id === this.space.id);
      if (found) return found;
      throw e;
    }
  }

  async reloadMembers() {
    this.members = await api.get(`/projects/${this.space.id}/members`);
    this.membersKnown = true;
    this.membersFailed = false;
  }
  reloadProject() {
    return this.load({ force: true });
  }

  /** A person by id, as far as you may know them: yourself, its owner, and for its owner everyone it is shared with. */
  user(id) {
    if (!id) return null;
    if (session.user?.id === id) return session.user;
    return [this.space?.owner, ...this.members.map((m) => m.user)].find((u) => u?.id === id) ?? null;
  }

  follow() {
    if (this.#followers++ === 0 && this.space) this.#subscribe();
    return () => {
      if (--this.#followers > 0) return;
      this.#unsubscribe?.();
      this.#unsubscribe = null;
    };
  }
  #subscribe() {
    this.#unsubscribe = live.subscribe([`project:${this.space.id}`], (ev) => ['project.updated', 'resync', 'revoked'].includes(ev.kind) && this.load({ force: true }));
  }
}

const cache = new Map();

/** The shared state of a space, by its name in any case. Call `.load()`. @returns {SpaceMeta} */
export function spaceMeta(name) {
  const key = String(name).toLowerCase();
  if (!cache.has(key)) cache.set(key, makeShared(() => new SpaceMeta(name)));
  return cache.get(key);
}

/** Forget everything: another person signs on. */
export function resetSpaces() {
  person++;
  inflight = null;
  again = false;
  cache.clear();
  Object.assign(spaces, { items: [], status: 'idle' });
}

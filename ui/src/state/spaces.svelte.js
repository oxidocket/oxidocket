// SPDX-License-Identifier: MPL-2.0

// Personal projects, which the code calls spaces: your own, those that people shared with you, and the one
// on the screen. Page screens use a `SpaceMeta` as they use the `ProjectMeta`
// of a project (pages/home.svelte.js).
import { untrack } from 'svelte';
import { api } from '../lib/api.js';
import { onForget } from '../lib/forget.js';
import { makeShared } from '../lib/shared.svelte.js';
import { writesPaused } from './instance.svelte.js';
import { live } from './live.svelte.js';
import { session } from './session.svelte.js';

export const isMine = (space) => !!space?.owner && space.owner.id === session.user?.id;
/** What a space is called where it stands alone, as on a button. */
export const spaceTitle = (space) => (isMine(space) ? 'My personal project' : `${space.name}’s personal project`);
/** And within a sentence. */
export const spaceInText = (space) => (isMine(space) ? 'your personal project' : `${space.name}’s personal project`);

/** Where one creates one's own: the Projects screen, with its dialog open. */
export const CREATE_SPACE = '/projects?new=personal';

// ---- Your own and those shared with you ----

export const spaces = $state({
  /** Newest first. @type {any[]} */ items: [],
  /** @type {'idle'|'loading'|'ready'|'error'} */ status: 'idle',
});
export const mySpace = () => spaces.items.find(isMine) ?? null;
export const sharedSpaces = () => spaces.items.filter((s) => !isMine(s));

let inflight = null;
let again = false;
export function loadSpaces({ force = false } = {}) {
  if (inflight) {
    again ||= force;
    return inflight;
  }
  if (spaces.status === 'ready' && !force) return Promise.resolve();
  if (spaces.status !== 'ready') spaces.status = 'loading';
  again = false;
  inflight = api
    .list('/spaces?shared_with=me&own=true&limit=100')
    .then((items) => {
      Object.assign(spaces, { items, status: 'ready' });
    })
    .catch(() => {
      if (spaces.status !== 'ready') spaces.status = 'error';
    })
    .finally(() => {
      inflight = null;
      if (again) loadSpaces({ force: true });
    });
  return inflight;
}

/** Which one it is about, a space of yours or one shared with you, changed. */
const CHANGED = 'space.updated';
/** They were switched on or off, perhaps. */
const SETTINGS = 'settings.updated';
const RELOADS = [CHANGED, SETTINGS, 'resync'];

/** Keep the list fresh while the shell shows it. */
export function followSpaces(userId) {
  return live.subscribe([`user:${userId}`, 'instance'], (ev) => RELOADS.includes(ev.kind) && loadSpaces({ force: true }));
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
  switched_off: 'Personal projects are switched off here. You can still read yours, and nobody else can.',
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
  /** Its owner has settings, and still an export while spaces are switched off. */
  get hasSettings() {
    return this.isAdmin || (isMine(this.space) && this.space.read_only === 'switched_off');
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
  #again = false;
  #stale = false;
  #followers = 0;
  #unsubscribe = null;
  /** The id of the space we follow, or null while we know of none. */
  #followed = null;

  constructor(name) {
    this.name = name;
  }

  adopt(space) {
    this.space = space;
    this.status = 'ready';
    this.error = '';
    this.over = false;
    this.#listen();
  }

  /** `quiet`: what is shown stays until there is an answer. */
  load({ force = false, quiet = false } = {}) {
    if (this.#loading) {
      // What is on its way may be from before the change.
      this.#again ||= force;
      return this.#loading;
    }
    if (this.status === 'ready' && (this.membersKnown || !this.isAdmin) && !force && !this.#stale) return Promise.resolve();
    if (this.status !== 'ready' && !quiet) this.status = 'loading';
    this.#stale = false;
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
        this.over ||= !!this.space?.access_expires_at;
        this.status = e?.status === 404 ? 'missing' : 'error';
        this.error = e?.message ?? '';
        if (e?.status === 404) {
          this.space = null;
          this.#listen();
        }
      })
      .finally(() => {
        this.#loading = null;
        if (!this.#again) return;
        this.#again = false;
        return this.load({ force: true, quiet: true });
      });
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
    this.#followers++;
    // An effect that follows it must not run again for every change in it.
    untrack(() => this.#listen());
    return () => {
      if (--this.#followers > 0) return;
      this.#unsubscribe?.();
      this.#unsubscribe = null;
      // Nobody tells us of changes now, so ask when it is on the screen again.
      this.#stale = true;
    };
  }

  /** Hear of what changes in it, and while there is none, of what is shared with you. */
  #listen() {
    const id = this.space?.id ?? null;
    if (!this.#followers || (this.#unsubscribe && this.#followed === id)) return;
    this.#unsubscribe?.();
    this.#followed = id;
    const topics = [`user:${session.user?.id}`, 'instance', ...(id ? [`project:${id}`] : [])];
    this.#unsubscribe = live.subscribe(topics, (ev) => {
      if (ev.kind === CHANGED && id && ev.data?.space_id !== id) return;
      if ([...RELOADS, 'project.updated', 'revoked'].includes(ev.kind)) this.load({ force: true, quiet: true });
    });
  }
}

const cache = new Map();

/** The shared state of a space, by its name in any case. Call `.load()`. @returns {SpaceMeta} */
export function spaceMeta(name) {
  const key = String(name).toLowerCase();
  if (!cache.has(key)) cache.set(key, makeShared(() => new SpaceMeta(name)));
  return cache.get(key);
}

export const resetSpaces = onForget(() => {
  inflight = null;
  again = false;
  cache.clear();
  Object.assign(spaces, { items: [], status: 'idle' });
});

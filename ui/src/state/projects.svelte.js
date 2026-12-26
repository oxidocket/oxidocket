// SPDX-License-Identifier: MPL-2.0

// The projects the user can see, archived ones included (screens that list
// active work leave those out). Shared by the sidebar, palette and Projects screen.
import { api } from '../lib/api.js';
import { onForget, samePerson } from '../lib/forget.js';
import { live } from './live.svelte.js';
import { withNew } from '../lib/lists.js';

export const projects = $state({
  /** @type {any[]} */ items: [],
  /** @type {'idle'|'loading'|'ready'|'error'} */ status: 'idle',
  error: '',
});

let inflight = null;
let again = false;
export function loadProjects({ force = false } = {}) {
  if (inflight) {
    // What is on its way may be from before the change.
    again ||= force;
    return inflight;
  }
  if (projects.status === 'ready' && !force) return Promise.resolve();
  if (projects.status !== 'ready') projects.status = 'loading';
  const still = samePerson();
  inflight = api
    .list('/projects?limit=100&archived=true')
    .then((items) => {
      if (!still()) return;
      projects.items = items;
      projects.status = 'ready';
      projects.error = '';
    })
    .catch((e) => {
      if (!still()) return;
      projects.status = 'error';
      projects.error = e.message;
    })
    .finally(() => {
      if (!still()) return;
      inflight = null;
      if (!again) return;
      again = false;
      return loadProjects({ force: true });
    });
  return inflight;
}

/** Keep the list current while the shell shows it: you were added to a project or removed, or have another role. */
export function followProjects(userId) {
  return live.subscribe([`user:${userId}`], (ev) => (ev.kind.startsWith('member.') || ev.kind === 'resync') && loadProjects({ force: true }));
}

export async function createProject(body) {
  const p = await api.post('/projects', body);
  projects.items = withNew(projects.items, p).toSorted((a, b) => a.name.localeCompare(b.name));
  // A list asked for before may lack it.
  if (inflight) again = true;
  return p;
}

export const resetProjects = onForget(() => {
  inflight = null;
  again = false;
  Object.assign(projects, { items: [], status: 'idle', error: '' });
});

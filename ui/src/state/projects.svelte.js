// SPDX-License-Identifier: MPL-2.0

// The projects the user can see, archived ones included (screens that list
// active work leave those out). Shared by the sidebar, palette and Projects screen.
import { api } from '../lib/api.js';
import { withNew } from '../lib/lists.js';

export const projects = $state({
  /** @type {any[]} */ items: [],
  /** @type {'idle'|'loading'|'ready'|'error'} */ status: 'idle',
  error: '',
});

let inflight = null;
/** Something changed while an answer was on its way. */
let stale = false;
export function loadProjects({ force = false } = {}) {
  if (inflight) {
    stale ||= force;
    return inflight;
  }
  if (projects.status === 'ready' && !force) return Promise.resolve();
  if (projects.status !== 'ready') projects.status = 'loading';
  inflight = api
    .list('/projects?limit=100&archived=true')
    .then((items) => {
      projects.items = items;
      projects.status = 'ready';
      projects.error = '';
    })
    .catch((e) => {
      projects.status = 'error';
      projects.error = e.message;
    })
    .finally(() => {
      inflight = null;
      if (!stale) return;
      stale = false;
      return loadProjects({ force: true });
    });
  return inflight;
}

export async function createProject(body) {
  const p = await api.post('/projects', body);
  projects.items = withNew(projects.items, p).toSorted((a, b) => a.name.localeCompare(b.name));
  // A list asked for before may lack it.
  if (inflight) stale = true;
  return p;
}

export function resetProjects() {
  projects.items = [];
  projects.status = 'idle';
}

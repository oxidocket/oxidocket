// SPDX-License-Identifier: MPL-2.0

// The projects the user can see, archived ones included (screens that list
// active work leave those out). Shared by the sidebar, palette and Projects screen.
import { api } from '../lib/api.js';

export const projects = $state({
  /** @type {any[]} */ items: [],
  /** @type {'idle'|'loading'|'ready'|'error'} */ status: 'idle',
  error: '',
});

let inflight = null;
export function loadProjects({ force = false } = {}) {
  if (inflight) return inflight;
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
    .finally(() => (inflight = null));
  return inflight;
}

export async function createProject(body) {
  const p = await api.post('/projects', body);
  projects.items = [...projects.items, p].sort((a, b) => a.name.localeCompare(b.name));
  return p;
}

export function resetProjects() {
  projects.items = [];
  projects.status = 'idle';
}

// SPDX-License-Identifier: MPL-2.0

// Who an `@mention` refers to, per project: only people who can see the
// project resolve (GET /projects/{key}/mentionable?usernames=…), so a
// mention of anyone else stays plain text and reveals nothing. Lookups are
// batched per project and cached for the session.
import { api } from '../lib/api.js';
import { onForget, samePerson } from '../lib/forget.js';

/** `${project}\n${username}` -> user, or null when not mentionable there. */
const known = $state({});
/** project -> names waiting for the next batch */
const queued = new Map();
let timer = null;

const keyOf = (project, name) => `${project}\n${name}`;

onForget(() => {
  for (const k in known) delete known[k];
  queued.clear();
});

/** Ask for any of `names` (lowercased) not looked up yet in `project`. */
export function requestMentions(project, names) {
  if (!project || !names?.length) return;
  for (const name of names) {
    const k = keyOf(project, name);
    if (k in known) continue;
    known[k] = undefined; // in flight
    if (!queued.has(project)) queued.set(project, new Set());
    queued.get(project).add(name);
  }
  if (queued.size && !timer) timer = setTimeout(flush, 30);
}

async function flush() {
  timer = null;
  const batches = [...queued];
  queued.clear();
  const still = samePerson();
  await Promise.all(
    batches.map(async ([project, set]) => {
      const names = [...set];
      for (let i = 0; i < names.length; i += 100) {
        const chunk = names.slice(i, i + 100);
        try {
          const users = await api.get(`/projects/${encodeURIComponent(project)}/mentionable?usernames=${encodeURIComponent(chunk.join(','))}`);
          if (!still()) return;
          const found = new Map(users.map((u) => [u.username.toLowerCase(), u]));
          for (const name of chunk) known[keyOf(project, name)] = found.get(name) ?? null;
        } catch {
          // Unknown for now: show plain text, and allow a later retry.
          for (const name of chunk) delete known[keyOf(project, name)];
        }
      }
    }),
  );
}

/** A resolver for renderMarkdown: lowercased username -> user (reactive). */
export function mentionResolver(project) {
  return (name) => (project ? known[keyOf(project, name)] : null) ?? null;
}

/** People to suggest while typing `@query` in `project`. */
export async function suggestMentions(project, query, { signal } = {}) {
  const q = new URLSearchParams({ limit: '8' });
  if (query) q.set('q', query);
  const still = samePerson();
  const users = await api.get(`/projects/${encodeURIComponent(project)}/mentionable?${q}`, { signal });
  if (!still()) return [];
  // Remember them: they can be mentioned here.
  for (const u of users) known[keyOf(project, u.username.toLowerCase())] = u;
  return users;
}

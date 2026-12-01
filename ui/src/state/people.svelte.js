// Active users, for assignee and member pickers (`GET /users?is_active=true`,
// which any signed-in user may list). Loaded once per session, on demand.
import { api } from '../lib/api.js';
import { toast } from './toasts.svelte.js';

export const people = $state({ /** @type {any[]} */ users: [], loaded: false });

let inflight = null;
export function loadPeople() {
  if (people.loaded) return Promise.resolve(people.users);
  inflight ??= api
    .get('/users?is_active=true&limit=200')
    .then((page) => {
      people.users = page.items ?? page;
      people.loaded = true;
      return people.users;
    })
    .catch(() => [])
    .finally(() => (inflight = null));
  return inflight;
}

/**
 * Assignee options: the project's members and admins first (only they can be
 * assigned), then other active users, whom a project admin can add on the fly.
 * @param {any} meta ProjectMeta @param {any} me signed-in user
 */
export function assigneeItems(meta, me) {
  const memberIds = new Set(meta.assignable.map((u) => u.id));
  const label = (u) => u.display_name || u.username;
  const byName = (a, b) => (a.id === me?.id ? -1 : b.id === me?.id ? 1 : label(a).localeCompare(label(b)));
  const members = [...meta.assignable].sort(byName).map((u) => ({ id: u.id, label: label(u), user: u, hint: u.id === me?.id ? 'you' : u.username, keywords: u.username }));
  const others = people.users
    .filter((u) => !memberIds.has(u.id))
    .sort(byName)
    .map((u) => ({
      id: u.id,
      label: label(u),
      user: u,
      keywords: u.username,
      hint: meta.isAdmin ? 'add to project' : 'not a member',
      disabled: !meta.isAdmin,
    }));
  return [{ id: null, label: 'Unassigned', user: null }, ...members, ...others];
}

/** Make sure `userId` can be assigned in the project, adding them as a member if you're an admin. */
export async function ensureAssignable(meta, userId) {
  if (!userId || meta.assignable.some((u) => u.id === userId)) return true;
  try {
    await api.post(`/projects/${encodeURIComponent(meta.key)}/members`, { user_id: userId, role: 'member' });
    await meta.reloadMembers();
    return true;
  } catch (e) {
    toast.error(`Couldn't add them to the project: ${e.message}`);
    return false;
  }
}

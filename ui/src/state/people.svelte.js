// SPDX-License-Identifier: MPL-2.0

// Active users, for assignee and member pickers (`GET /users?is_active=true`,
// which any signed-in user may list). Loaded once per session, on demand.
import { api } from '../lib/api.js';
import { onForget, samePerson } from '../lib/forget.js';
import { toast } from './toasts.svelte.js';
import { confirmAction } from './confirm.svelte.js';
import { errorText, failToast } from './issues.svelte.js';

export const people = $state({ /** @type {any[]} */ users: [], loaded: false });

let inflight = null;
export function loadPeople() {
  if (people.loaded) return Promise.resolve(people.users);
  if (inflight) return inflight;
  const still = samePerson();
  inflight = api
    .get('/users?is_active=true&limit=200')
    .then((page) => {
      if (!still()) return [];
      people.users = page.items ?? page;
      people.loaded = true;
      return people.users;
    })
    .catch(() => [])
    .finally(() => still() && (inflight = null));
  return inflight;
}
onForget(() => {
  inflight = null;
  Object.assign(people, { users: [], loaded: false });
});

/**
 * Assignee options: the project's members and admins first (only they can be
 * assigned), then everyone else: project viewers, whom an admin can make
 * members, and other active users, whom an admin can add as members.
 * @param {any} meta ProjectMeta @param {any} me signed-in user
 */
export function assigneeItems(meta, me) {
  const memberIds = new Set(meta.assignable.map((u) => u.id));
  const label = (u) => u.display_name || u.username;
  const byName = (a, b) => (a.id === me?.id ? -1 : b.id === me?.id ? 1 : label(a).localeCompare(label(b)));
  const members = [...meta.assignable].sort(byName).map((u) => ({ id: u.id, label: label(u), user: u, hint: u.id === me?.id ? 'you' : u.username, keywords: u.username }));
  const viewerIds = new Set(meta.members.filter((m) => m.role === 'viewer').map((m) => m.user.id));
  const known = new Map([...people.users, ...meta.members.map((m) => m.user)].map((u) => [u.id, u]));
  const others = [...known.values()]
    .filter((u) => !memberIds.has(u.id))
    .sort(byName)
    .map((u) => {
      const viewer = viewerIds.has(u.id);
      return {
        id: u.id,
        label: label(u),
        user: u,
        keywords: u.username,
        hint: meta.isAdmin ? (viewer ? 'make member' : 'add to project') : viewer ? 'viewer' : 'not a member',
        disabled: !meta.isAdmin,
      };
    });
  return [{ id: null, label: 'Unassigned', user: null }, ...members, ...others];
}

/**
 * Make sure `userId` can be assigned in the project (admins only): a viewer
 * becomes a member, anyone else is added as one. The success toast says so,
 * because it changes who can edit the project.
 */
export async function ensureAssignable(meta, userId) {
  if (!userId || meta.assignable.some((u) => u.id === userId)) return true;
  const base = `/projects/${encodeURIComponent(meta.key)}/members`;
  const viewer = meta.members.find((m) => m.user.id === userId);
  const who = viewer?.user ?? people.users.find((x) => x.id === userId);
  const name = who?.display_name || who?.username || 'This person';
  const project = meta.project?.name ?? meta.key;
  const ok = await confirmAction(
    viewer
      ? { title: `Make ${name} a member?`, body: `${name} can only view ${project}. To be assigned, they need to be a member, who can create and edit issues.`, confirmLabel: 'Make member and assign' }
      : { title: `Add ${name} to ${project}?`, body: `${name} isn't in ${project} yet. Assigning adds them as a member, who can see and edit its issues.`, confirmLabel: 'Add and assign' },
  );
  if (!ok) return false;
  try {
    if (viewer) await api.patch(`${base}/${userId}`, { role: 'member' });
    else await api.post(base, { user_id: userId, role: 'member' });
    toast.info(`${name} ${viewer ? 'can now edit' : 'joined'} ${project} as a member`);
    await meta.reloadMembers();
    return true;
  } catch (e) {
    failToast(`${name} wasn't added to ${project}`, e);
    return false;
  }
}

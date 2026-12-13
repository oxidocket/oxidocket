// SPDX-License-Identifier: MPL-2.0

// Saved filters: the calls both the search page and the filters list make.
import { api } from '../lib/api.js';
import { toast } from '../state/toasts.svelte.js';
import { failToast } from '../state/issues.svelte.js';
import { confirmAction } from '../state/confirm.svelte.js';
import { searchHref } from '../lib/oql/url.js';

export const VISIBILITY = [
  { value: 'private', label: 'Only me' },
  { value: 'project', label: 'People in a project' },
  { value: 'public', label: 'Everyone signed in' },
];

const path = (id) => `/filters/${encodeURIComponent(id)}`;

/** Where a filter opens: the search page, running it as you. */
export const filterHref = (f) => searchHref({ filter: f.id });

/** Who can see a filter, in a few words. */
export function sharedWith(f) {
  if (f.visibility === 'public') return 'Everyone';
  if (f.visibility === 'project') return f.project ? `People in ${f.project.key}` : 'People in a project';
  return f.is_owner ? 'Only you' : 'Only the owner';
}

export const getFilter = (id, opts) => api.get(path(id), opts);
export const saveFilter = (id, body) => (id ? api.patch(path(id), body) : api.post('/filters', body));

/** Star or unstar; returns the updated filter, or null after a toast. */
export async function setStar(f, starred) {
  try {
    if (starred) return await api.put(`${path(f.id)}/star`);
    await api.delete(`${path(f.id)}/star`);
    return { ...f, starred: false, stars: Math.max(0, f.stars - 1) };
  } catch (e) {
    failToast(starred ? `“${f.name}” wasn’t starred` : `“${f.name}” wasn’t unstarred`, e);
    return null;
  }
}

/** Ask, then delete. True when deleted. */
export async function deleteFilter(f) {
  const others = !f.is_owner;
  const ok = await confirmAction({
    title: `Delete “${f.name}”?`,
    body: others
      ? `This filter belongs to ${f.owner?.display_name || f.owner?.username || 'someone else'}. Deleting it removes it for everyone it is shared with.`
      : f.visibility === 'private'
        ? 'The query is gone for good. Issues are not affected.'
        : 'It disappears for everyone it is shared with. Issues are not affected.',
    confirmLabel: 'Delete filter',
    danger: true,
  });
  if (!ok) return false;
  try {
    await api.delete(path(f.id));
    toast.success(`Deleted “${f.name}”`);
    return true;
  } catch (e) {
    failToast(`“${f.name}” wasn’t deleted`, e);
    return false;
  }
}

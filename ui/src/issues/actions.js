// SPDX-License-Identifier: MPL-2.0

// Field edits shared by the detail sidebar, list rows and shortcuts. Each
// sends the PATCH and shows the result at once (optimistic, see editIssue).
import { editIssue } from '../state/issues.svelte.js';
import { ensureAssignable } from '../state/people.svelte.js';

const userRef = (u) => (u ? { id: u.id, username: u.username, display_name: u.display_name, avatar_url: u.avatar_url ?? null } : null);
export const statusRef = (s) => ({ id: s.id, name: s.name, category: s.category, color: s.color });
export const typeRef = (t) => ({ id: t.id, name: t.name, icon: t.icon, color: t.color });

/** The PATCH body and optimistic fields for setting `field` to `value`. */
export function changeFor(meta, field, value) {
  switch (field) {
    case 'status': {
      const s = meta.statuses.find((x) => x.id === value);
      return s && { changes: { status_id: s.id }, optimistic: { status: statusRef(s) } };
    }
    case 'type': {
      const t = meta.types.find((x) => x.id === value);
      return t && { changes: { type_id: t.id }, optimistic: { type: typeRef(t) } };
    }
    case 'assignee':
      return { changes: { assignee_id: value }, optimistic: { assignee: userRef(value ? meta.user(value) : null) } };
    case 'priority':
      return { changes: { priority: value }, optimistic: { priority: value } };
    case 'labels':
      return { changes: { labels: value }, optimistic: { labels: value } };
    default:
      return null;
  }
}

/** Set one field of an issue. Assigning a non-member first adds them (admins only). */
export async function setField(meta, issue, field, value) {
  if (field === 'assignee' && !(await ensureAssignable(meta, value))) return null;
  const c = changeFor(meta, field, value);
  return c ? editIssue(issue.key, c.changes, c.optimistic) : null;
}

// SPDX-License-Identifier: MPL-2.0

// The shared issue store (lib/issueStore.js) and the edits every issue screen
// uses. Edits are optimistic: they show at once, roll back on failure and
// explain the failure in a toast.
import { api } from '../lib/api.js';
import { createIssueStore } from '../lib/issueStore.js';
import { onForget, samePerson } from '../lib/forget.js';
import { createPrefetcher, issuePaths } from '../lib/prefetch.js';
import { toast } from './toasts.svelte.js';
import { isRetryable } from '../lib/connection.js';

export const issueStore = createIssueStore({ api });

// An issue's sections (activity, links, watchers, sub-issues) start loading
// with the issue itself instead of after it (lib/prefetch.js).
const sections = createPrefetcher({ get: (path) => api.get(path) });
onForget(() => {
  issueStore.clear();
  sections.clear();
});
export function prefetchSections(key) {
  for (const path of Object.values(issuePaths(key))) sections.prefetch(path);
}
/** A section's data: the prefetched response if there is one, else a fresh GET. */
export const fetchSection = (path, opts) => sections.take(path) ?? api.get(path, opts);

/** Human words for API fields, for toasts and the activity timeline. */
export const FIELD_LABEL = {
  summary: 'summary',
  description: 'description',
  type: 'type',
  status: 'status',
  priority: 'priority',
  assignee: 'assignee',
  labels: 'labels',
  due_date: 'due date',
  estimate: 'estimate',
  parent: 'parent',
  rank: 'rank',
};

/** The first validation message, or the error's message. */
export function errorText(e) {
  // Field errors are fragments ("must be between 0 and 100000"): name the field.
  const [field, msgs] = Object.entries(e?.fieldErrors ?? {})[0] ?? [];
  const msg = Array.isArray(msgs) ? msgs[0] : msgs;
  const text = msg ? (/^[a-z]/.test(msg) ? `${String(field).replace(/_id$/, '').replace(/_/g, ' ')} ${msg}` : msg) : (e?.message ?? 'Something went wrong');
  // Server messages are fragments ("a project must keep…"): make them sentences.
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/**
 * Report a failed write. Silent when maintenance mode refused it, or the
 * account changed underneath: those have their own notice (one message, not
 * one per failed action).
 * @param {string} prefix e.g. "OXI-1 wasn't updated" ("" for just the reason)
 * @param {() => void} [retry] offered as "Retry" when trying again may work (offline, server trouble)
 */
export function failToast(prefix, e, retry) {
  if (e?.maintenance || e?.identityChanged) return;
  const text = prefix ? `${prefix}: ${errorText(e)}` : errorText(e);
  if (retry && isRetryable(e)) toast.error(text, { action: { label: 'Retry', run: retry } });
  else toast.error(text);
}

/**
 * Optimistically edit an issue. Returns the updated issue, or null after a
 * rollback (the toast has already explained why).
 * @param {string} ref issue key or id
 * @param {any} changes PATCH body
 * @param {any} [optimistic] fields as the API returns them, shown immediately
 */
export async function editIssue(ref, changes, optimistic = {}) {
  try {
    return await issueStore.update(ref, changes, optimistic);
  } catch (e) {
    const key = issueStore.get(ref)?.key ?? ref;
    failToast(`${key} wasn't updated`, e, () => editIssue(ref, changes, optimistic));
    return null;
  }
}

/**
 * Apply the same change to many issues of a project at once (all or nothing).
 * Returns true on success; on failure every issue rolls back and a toast explains.
 * @param {string} projectKey @param {string[]} keys @param {any} changes @param {any} [optimistic]
 */
export async function bulkEdit(projectKey, keys, changes, optimistic = {}) {
  const still = samePerson();
  const releases = keys.map((k) => issueStore.stage(k, optimistic));
  try {
    const updated = await api.post(`/projects/${encodeURIComponent(projectKey)}/issues/bulk-update`, { issues: keys, changes });
    releases.forEach((r) => r({ silent: true }));
    if (still()) issueStore.putMany(updated);
    toast.success(`Updated ${updated.length} ${updated.length === 1 ? 'issue' : 'issues'}`);
    return true;
  } catch (e) {
    releases.forEach((r) => r());
    failToast(`No issues were updated`, e, () => bulkEdit(projectKey, keys, changes, optimistic));
    return false;
  }
}

export const PRIORITIES = [
  { id: 'highest', label: 'Highest', icon: 'priority-highest', tone: 'danger' },
  { id: 'high', label: 'High', icon: 'priority-high', tone: 'warn' },
  { id: 'medium', label: 'Medium', icon: 'priority-medium', tone: 'neutral' },
  { id: 'low', label: 'Low', icon: 'priority-low', tone: 'info' },
  { id: 'lowest', label: 'Lowest', icon: 'priority-lowest', tone: 'info' },
];
export const priorityOf = (id) => PRIORITIES.find((p) => p.id === id) ?? PRIORITIES[2];

export const LINK_KINDS = [
  { id: 'blocks', label: 'blocks' },
  { id: 'is_blocked_by', label: 'is blocked by' },
  { id: 'relates_to', label: 'relates to' },
  { id: 'duplicates', label: 'duplicates' },
  { id: 'is_duplicated_by', label: 'is duplicated by' },
];

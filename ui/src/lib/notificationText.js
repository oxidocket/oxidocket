// SPDX-License-Identifier: MPL-2.0

// Words for notifications: what happened, from the reader's point of view.

const ORDER = ['space_imported', 'mentioned', 'assigned', 'resolved', 'commented', 'updated'];

const FIELD_NAMES = {
  due_date: 'due date',
  type: 'type',
  parent: 'parent',
};

/** "priority, status and due date" */
export function fieldList(fields = []) {
  const names = fields.map((f) => FIELD_NAMES[f] ?? f.replace(/_/g, ' '));
  if (names.length <= 1) return names.join('');
  return `${names.slice(0, -1).join(', ')} and ${names.at(-1)}`;
}

function phrase(reason, n) {
  switch (reason) {
    case 'mentioned':
      return n.comment_id ? 'mentioned you in a comment' : 'mentioned you';
    case 'assigned':
      return 'assigned it to you';
    case 'resolved':
      return 'moved it to done';
    case 'commented':
      return 'commented';
    case 'updated':
      return n.fields?.length ? `changed ${fieldList(n.fields)}` : 'changed it';
    case 'space_imported':
      return 'imported your personal space from an archive';
    default:
      return reason;
  }
}

/** Reasons, most important first. */
export const sortReasons = (reasons = []) => [...reasons].sort((a, b) => ORDER.indexOf(a) - ORDER.indexOf(b));

/**
 * One notification as words.
 * @returns {{ who: string, text: string, more: string }}
 *   `who` the actor, `text` the main thing ("mentioned you"), `more` the rest
 *   ("also commented · 3 updates").
 */
export function describeNotification(n) {
  const who = n.actor?.display_name || n.actor?.username || 'Someone';
  const [first, ...rest] = sortReasons(n.reasons);
  const text = phrase(first, n);
  const parts = [];
  // Nothing twice: "moved it to done" already says the status changed, and
  // "mentioned you in a comment" already says there is a comment.
  const resolved = (n.reasons ?? []).includes('resolved');
  const fields = resolved ? (n.fields ?? []).filter((f) => f !== 'status') : n.fields;
  const said = (r) => (r === 'updated' && resolved && !fields.length) || (r === 'commented' && first === 'mentioned' && n.comment_id);
  const others = rest.filter((r) => !said(r));
  if (others.length) parts.push(`also ${others.map((r) => phrase(r, { ...n, fields })).join(', ')}`);
  if (n.events > 1) parts.push(eventCount(n));
  return { who, text, more: parts.join(' · ') };
}

/** "3 comments", "4 updates" (edits only) or "5 changes" (a mix). */
export function eventCount({ events, comments = 0 }) {
  if (comments === events) return `${events} comments`;
  if (comments === 0) return `${events} updates`;
  return `${events} changes`;
}

/** Group notifications by issue, keeping the newest-first order of each group's first entry. */
export function groupByIssue(items = []) {
  const groups = new Map();
  for (const n of items) {
    const g = groups.get(n.issue.id) ?? { issue: n.issue, items: [] };
    g.items.push(n);
    groups.set(n.issue.id, g);
  }
  return [...groups.values()].map((g) => ({ ...g, unread: g.items.filter((n) => !n.read_at).length }));
}

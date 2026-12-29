// SPDX-License-Identifier: MPL-2.0

// Words for notifications: what happened, from the reader's point of view.
import { serverNow } from './clock.js';
import { formatCount } from './format.js';
import { basePath } from './pages/paths.js';
import { stripBidi } from './text.js';

// Those about a personal space first: they are the ones nobody can switch off.
const ORDER = ['space_opened', 'space_reassigned', 'space_imported', 'mentioned', 'assigned', 'resolved', 'commented', 'updated'];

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

// The server counts so far and no further.
const COUNTED = 1000;
const upTo = (most, count) => `${formatCount(count)}${count >= most ? ' or more' : ''}`;
/** "12 unread", "1,000 or more unread" */
export const unreadText = (count) => `${upTo(COUNTED, count)} unread`;
/** "1 other page", "999 or more other pages": besides the one that is named. */
export const otherPages = (count) => `${upTo(COUNTED - 1, count)} other ${count === 1 ? 'page' : 'pages'}`;

function phrase(reason, n) {
  switch (reason) {
    case 'mentioned':
      if (n.more_pages_count) return `mentioned you here and in ${otherPages(n.more_pages_count)}`;
      return n.comment_id ? 'mentioned you in a comment' : 'mentioned you';
    case 'assigned':
      return 'assigned it to you';
    case 'resolved':
      return 'moved it to done';
    case 'commented':
      return 'commented';
    case 'updated':
      return n.fields?.length ? `changed ${fieldList(n.fields)}` : 'changed it';
    case 'space_opened':
      return 'opened your personal project to read it';
    case 'space_reassigned':
      return 'gave your personal project to someone else while your account was not active';
    case 'space_imported':
      return 'imported your personal project from an archive';
    default:
      return reason;
  }
}

/** Reasons, most important first. */
export const sortReasons = (reasons = []) => [...reasons].sort((a, b) => ORDER.indexOf(a) - ORDER.indexOf(b));

/**
 * One notification as words.
 * @returns {{ who: string, text: string, more: string, quote?: string }}
 *   `who` the actor, `text` the main thing ("mentioned you"), `more` the rest
 *   ("also commented · 3 updates"). What someone wrote is in `quote`.
 */
export function describeNotification(n) {
  // Only administrators do these. Without a name, it was the master key or the account is deleted.
  const who = n.actor?.display_name || n.actor?.username || (n.space ? 'An administrator' : 'Someone');
  if (n.space) return { who, text: phrase(sortReasons(n.reasons)[0], n), more: accessText(n.space.access_expires_at), quote: n.space.reason ?? '' };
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
  // For a page these are pages, which the text counts.
  if (n.events > 1 && !n.page) parts.push(eventCount(n));
  return { who, text, more: parts.join(' · ') };
}

/** How long an administrator can read, or could. */
function accessText(until, now = serverNow()) {
  if (!until) return '';
  const time = new Date(until).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
  return Date.parse(until) > now ? `They can read it until ${time}` : `They could read it until ${time}`;
}

/** "3 comments", "4 updates" (edits only) or "5 changes" (a mix). */
export function eventCount({ events, comments = 0 }) {
  if (comments === events) return `${events} comments`;
  if (comments === 0) return `${events} updates`;
  return `${events} changes`;
}

/**
 * What a notification is about: an issue, a page or a personal space.
 * `mine`: your personal space, as you may have lost the one it is about (null), or undefined while we do not know.
 * @returns {{ id: string, title: string, key?: string, page?: any, home: string|null, href: string } | null}
 *   `home` where the thing itself is, `href` where this notification leads; null when the thing was deleted just now
 */
export function subjectOf(n, mine) {
  if (n.space) {
    const home = mine?.id === n.space.id ? basePath({ space: mine.name }) : null;
    return { id: n.space.id, title: mine === undefined || home ? 'Your personal project' : 'Your former personal project', home, href: home ?? '/projects' };
  }
  if (n.page) return { id: n.page.id, title: stripBidi(n.page.title), page: n.page, home: n.page.path, href: n.page.path };
  if (!n.issue) return null;
  const home = `/issues/${encodeURIComponent(n.issue.key)}`;
  return { id: n.issue.id, key: n.issue.key, title: n.issue.summary, home, href: home + (n.comment_id ? `#comment-${n.comment_id}` : '') };
}

/** Group notifications by what they are about, keeping the newest-first order of each group's first entry. */
export function groupBySubject(items = [], mine) {
  const groups = new Map();
  for (const n of items) {
    const subject = subjectOf(n, mine);
    if (!subject) continue;
    const g = groups.get(subject.id) ?? { subject, items: [] };
    g.items.push({ ...n, href: subject.href });
    groups.set(subject.id, g);
  }
  return [...groups.values()].map((g) => ({ ...g, unread: g.items.filter((n) => !n.read_at).length }));
}

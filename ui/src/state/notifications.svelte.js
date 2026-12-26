// SPDX-License-Identifier: MPL-2.0

// Your notifications: the unread count behind the bell (kept live over the
// `user:<id>` SSE topic) and the inbox list. The server decides who is told
// what (mentions, assignments, comments, changes and resolution on issues you
// watch) and hides notifications about projects you can no longer see.
import { api } from '../lib/api.js';
import { onForget } from '../lib/forget.js';
import { withMore } from '../lib/lists.js';
import { live } from './live.svelte.js';
import { session } from './session.svelte.js';
import { failToast } from './issues.svelte.js';

export const notifications = $state({
  unread: 0,
  /** @type {any[]} */ items: [],
  /** @type {string|null} */ next: null,
  loading: false,
  loaded: false,
  /** What did not load: the list, or `older` entries. @type {null | 'list' | 'older'} */
  failed: null,
  /** Bumped whenever the server says something changed (the inbox refetches). */
  rev: 0,
  /** Bumped when a new notification arrives live (the bell announces it). */
  arrived: 0,
});

/** The number the server gave, or the last one: it can be too busy to count. */
const counted = (unread) => unread ?? notifications.unread;

/** Fetch the unread count (bell badge). */
export async function refreshUnread() {
  try {
    const { unread } = await api.get('/notifications/unread-count');
    notifications.unread = counted(unread);
  } catch {
    /* the badge keeps its last value */
  }
}

/**
 * Follow the signed-in user's notifications for as long as the returned
 * function is not called (the shell does this once).
 */
export function followNotifications(userId) {
  refreshUnread();
  return live.subscribe([`user:${userId}`], (ev) => {
    if (ev.kind === 'resync') {
      refreshUnread();
      notifications.rev++;
      return;
    }
    if (ev.kind === 'notification.created') {
      // Without a number: it may belong to an entry that is counted already.
      notifications.unread = ev.data?.unread ?? Math.max(1, notifications.unread);
      notifications.rev++;
      notifications.arrived++;
    } else if (ev.kind === 'notifications.read') {
      notifications.unread = counted(ev.data?.unread);
      notifications.rev++;
    }
  });
}

/** Load the first page (or `more` for the next one). */
let seq = 0;
/** Whether the list has only what is unread. */
let ofUnread = false;
onForget(() => {
  Object.assign(notifications, { unread: 0, items: [], next: null, loading: false, loaded: false, failed: null });
});
export async function loadInbox({ more = false, unreadOnly = false } = {}) {
  if (more && notifications.loading) return;
  const mine = ++seq; // the latest request wins (tab switches, live refreshes)
  notifications.loading = true;
  // The other list stays until this one is there, or will not come.
  const other = ofUnread !== unreadOnly;
  try {
    const q = new URLSearchParams({ limit: '50' });
    if (unreadOnly) q.set('unread', 'true');
    if (more && notifications.next) q.set('cursor', notifications.next);
    const page = await api.get(`/notifications?${q}`);
    if (mine !== seq) return;
    notifications.items = more ? withMore(notifications.items, page.items) : page.items;
    notifications.next = page.next_cursor ?? null;
    notifications.loaded = true;
    notifications.failed = null;
    ofUnread = unreadOnly;
  } catch {
    if (mine !== seq) return;
    if (other) Object.assign(notifications, { items: [], next: null, loaded: false });
    notifications.failed = more ? 'older' : 'list';
  } finally {
    if (mine === seq) notifications.loading = false;
  }
}

/** Mark these notifications read (optimistically), or all of them with `null`. */
export async function markRead(ids) {
  const now = new Date().toISOString();
  const before = notifications.items;
  const hit = (n) => !n.read_at && (ids === null || ids.includes(n.id));
  const changed = before.filter(hit).length;
  if (ids !== null && !changed) return;
  notifications.items = before.map((n) => (hit(n) ? { ...n, read_at: now } : n));
  const unreadBefore = notifications.unread;
  notifications.unread = ids === null ? 0 : Math.max(0, unreadBefore - changed);
  try {
    const res = await api.post('/notifications/read', ids === null ? { all: true } : { ids });
    notifications.unread = counted(res.unread);
  } catch (e) {
    notifications.items = before;
    notifications.unread = unreadBefore;
    failToast(`Couldn't mark notifications read`, e);
  }
}

export const markAllRead = () => markRead(null);

/** Is anyone signed in to have notifications? (Commands use it.) */
export const signedIn = () => session.status === 'authed';

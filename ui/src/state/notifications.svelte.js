// SPDX-License-Identifier: MPL-2.0

// Your notifications: the unread count behind the bell (kept live over the
// `user:<id>` SSE topic) and the inbox list. The server decides who is told
// what (mentions, assignments, comments, changes and resolution on issues you
// watch) and hides notifications about projects you can no longer see.
import { api } from '../lib/api.js';
import { onForget, samePerson } from '../lib/forget.js';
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
  /** Bumped whenever the server says something changed (the inbox refetches). */
  rev: 0,
  /** Bumped when a new notification arrives live (the bell announces it). */
  arrived: 0,
});

/** Fetch the unread count (bell badge). */
export async function refreshUnread() {
  const still = samePerson();
  try {
    const { unread } = await api.get('/notifications/unread-count');
    if (still()) notifications.unread = unread ?? 0;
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
      notifications.unread = ev.data?.unread ?? notifications.unread + 1;
      notifications.rev++;
      notifications.arrived++;
    } else if (ev.kind === 'notifications.read') {
      notifications.unread = ev.data?.unread ?? notifications.unread;
      notifications.rev++;
    }
  });
}

/** Load the first page (or `more` for the next one). */
let seq = 0;
onForget(() => {
  seq++;
  Object.assign(notifications, { unread: 0, items: [], next: null, loading: false, loaded: false });
});
export async function loadInbox({ more = false, unreadOnly = false } = {}) {
  if (more && notifications.loading) return;
  const mine = ++seq; // the latest request wins (tab switches, live refreshes)
  notifications.loading = true;
  try {
    const q = new URLSearchParams({ limit: '50' });
    if (unreadOnly) q.set('unread', 'true');
    if (more && notifications.next) q.set('cursor', notifications.next);
    const page = await api.get(`/notifications?${q}`);
    if (mine !== seq) return;
    notifications.items = more ? withMore(notifications.items, page.items) : page.items;
    notifications.next = page.next_cursor ?? null;
    notifications.loaded = true;
  } catch (e) {
    if (mine === seq) failToast(`Couldn't load notifications`, e);
  } finally {
    if (mine === seq) notifications.loading = false;
  }
}

/** Mark these notifications read (optimistically), or all of them with `null`. */
export async function markRead(ids) {
  const still = samePerson();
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
    if (still()) notifications.unread = res.unread;
  } catch (e) {
    if (!still()) return;
    notifications.items = before;
    notifications.unread = unreadBefore;
    failToast(`Couldn't mark notifications read`, e);
  }
}

export const markAllRead = () => markRead(null);

/** Is anyone signed in to have notifications? (Commands use it.) */
export const signedIn = () => session.status === 'authed';

// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The inbox with notices that are about no issue: those about your space and about pages.
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(async () => []), post: vi.fn(), patch: vi.fn() } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: vi.fn(() => () => {}) }, liveState: { status: 'live' } }));

const { api, ApiError } = await import('../lib/api.js');
const { live } = await import('../state/live.svelte.js');
const { toasts } = await import('../state/toasts.svelte.js');
const { followNotifications, notifications, refreshUnread } = await import('../state/notifications.svelte.js');
const { session } = await import('../state/session.svelte.js');
const { resetSpaces } = await import('../state/spaces.svelte.js');
const { default: Notifications } = await import('./Notifications.svelte');

const ada = { id: 'a', username: 'ada', display_name: 'Ada' };
const root = { id: 'r', username: 'root', display_name: 'Root' };
const at = '2026-01-01T10:00:00Z';
const notice = (more) => ({ id: more.reasons[0], issue: null, space: { id: 's1', reason: null, access_expires_at: null }, actor: root, fields: [], comment_id: null, events: 1, comments: 0, read_at: null, created_at: at, updated_at: at, ...more });
let component;
beforeEach(() => {
  resetSpaces();
  api.list.mockResolvedValue([]);
  session.user = ada;
});
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
});
async function start(...items) {
  api.get.mockImplementation(async (path) => (path.startsWith('/notifications') ? { items, next_cursor: null, unread: items.length, count: items.length } : { items: [], next_cursor: null }));
  component = mount(Notifications, { target: document.body, props: { params: {}, query: {} } });
  await vi.waitFor(() => (flushSync(), expect(document.querySelectorAll('.entry')).toHaveLength(items.length)));
}
const entries = () => [...document.querySelectorAll('a.entry')];

it('shows who read your space and why, and leads to it', async () => {
  api.list.mockResolvedValue([{ id: 's1', name: 'ada', owner: ada, visibility: 'private', my_role: 'admin', shared_with_me: false, read_only: null, access_expires_at: null }]);
  await start(notice({ reasons: ['space_opened'], space: { id: 's1', reason: 'Ticket 7', access_expires_at: '2026-01-01T11:00:00Z' } }));
  expect(document.querySelector('article h2').textContent.trim()).toBe('Your personal space');
  expect(entries()[0].textContent).toContain('Root opened your personal space to read it');
  expect(entries()[0].textContent).toContain('Ticket 7');
  expect(entries()[0].getAttribute('href')).toBe('/u/ada');
});

it('says that a space was given away, also when nobody is named', async () => {
  await start(notice({ reasons: ['space_reassigned'], actor: null }));
  expect(entries()[0].textContent).toContain('An administrator gave your personal space to someone else');
  expect(entries()[0].getAttribute('href')).toBe('/u');
});

const page = (id, title) => ({ id, short_id: `${id}short`, title, path: `/projects/OPS/pages/${id}`, project: { id: 'p', key: 'OPS', name: 'Operations' }, space: null, ancestors: [{ id: 'r', title: 'Runbooks' }] });
const mention = (more) => notice({ reasons: ['mentioned'], space: null, page: page('g1', 'Backups'), more_pages: [], more_pages_count: 0, ...more });

it('leads to the page someone mentioned you in, and says where it is', async () => {
  await start(mention());
  expect(document.querySelector('article h2').textContent.trim()).toBe('Backups');
  expect(document.querySelector('article header').textContent).toContain('Operations / Runbooks');
  expect(entries()[0].textContent).toContain('Root mentioned you');
  expect(entries()[0].getAttribute('href')).toBe('/projects/OPS/pages/g1');
  expect(document.querySelector('details')).toBeNull();
});

it('lists the other pages one entry stands for, and says how many it does not list', async () => {
  await start(mention({ more_pages: [page('g2', 'Restore'), page('g3', 'On call')], more_pages_count: 7, events: 8 }));
  const others = document.querySelector('details');
  expect(others.querySelector('summary').textContent).toBe('Other pages');
  expect([...others.querySelectorAll('a')].map((a) => [a.textContent, a.getAttribute('href')])).toEqual([
    ['Restore', '/projects/OPS/pages/g2'],
    ['On call', '/projects/OPS/pages/g3'],
  ]);
  expect(others.textContent).toContain('and 5 more mentions');
});

it('says something about pages that cannot be named any more, and leads nowhere', async () => {
  api.post.mockResolvedValue({ marked: 1, unread: 0 });
  await start(mention({ page: null, more_pages_count: 7, events: 27 }));
  const entry = document.querySelector('[data-entry]');
  expect([entry.tagName, entry.hasAttribute('href')]).toEqual(['BUTTON', false]);
  expect(document.querySelector('article h2').textContent.trim()).toBe('Several pages');
  expect(entry.textContent).toContain('Root mentioned you 7 times in pages');
  const before = location.href;
  entry.click();
  await vi.waitFor(() => (flushSync(), expect(api.post).toHaveBeenCalledWith('/notifications/read', { ids: ['mentioned'] })));
  expect(location.href).toBe(before);
});

it('offers to try again when the server is too busy, and keeps what is there', async () => {
  await start(mention());
  const inbox = api.get.getMockImplementation();
  const busy = async (path) => {
    if (path.startsWith('/notifications')) throw new ApiError(503, { type: 'overloaded' });
    return inbox(path);
  };
  const again = () => [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Try again');
  api.get.mockImplementation(busy);
  notifications.rev++;
  await vi.waitFor(() => (flushSync(), expect(again()).toBeTruthy()));
  expect(entries()).toHaveLength(1);
  expect(toasts.items).toEqual([]);
  // The other list is not passed off as this one.
  [...document.querySelectorAll('[role=tab]')].find((t) => t.textContent.trim() === 'Unread').click();
  await vi.waitFor(() => (flushSync(), expect(document.body.textContent).toContain('Notifications didn’t load')));
  expect(entries()).toHaveLength(0);
  api.get.mockImplementation(inbox);
  again().click();
  await vi.waitFor(() => (flushSync(), expect(entries()).toHaveLength(1)));
  expect(again()).toBeUndefined();
});

it('keeps the last known number when the server cannot count', async () => {
  let hear;
  live.subscribe.mockImplementation((_, fn) => ((hear = fn), () => {}));
  await start();
  api.get.mockResolvedValue({ unread: 4 });
  followNotifications('a');
  await vi.waitFor(() => expect(notifications.unread).toBe(4));
  hear({ kind: 'notification.created', data: { unread: null } });
  hear({ kind: 'notifications.read', data: { unread: null } });
  expect(notifications.unread).toBe(4);
  api.get.mockRejectedValue(new ApiError(503, {}));
  await refreshUnread();
  expect([notifications.unread, toasts.items]).toEqual([4, []]);
  notifications.unread = 0;
  // There is at least the one.
  hear({ kind: 'notification.created', data: { unread: null } });
  expect(notifications.unread).toBe(1);
});

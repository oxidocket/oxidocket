// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The inbox with notices that are about no issue: those about your space and about pages.
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(async () => []), post: vi.fn(), patch: vi.fn() } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { api } = await import('../lib/api.js');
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
  await vi.waitFor(() => (flushSync(), expect(document.querySelectorAll('a.entry')).toHaveLength(items.length)));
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
  expect(others.textContent).toContain('and 5 more');
});

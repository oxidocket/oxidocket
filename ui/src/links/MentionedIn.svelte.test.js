// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// What mentions a page or an issue.
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

let handler;
vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), post: vi.fn(async () => {}) } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: (_, fn) => ((handler = fn), () => (handler = null)) }, liveState: { status: 'live' } }));

const { api } = await import('../lib/api.js');
const { default: MentionedIn } = await import('./MentionedIn.svelte');

const page = (id, title = `Page ${id}`) => ({ id, short_id: `${id}`, title, path: `/projects/OPS/pages/${id}`, project: { id: 'p', key: 'OPS', name: 'Operations' }, space: null, ancestors: [] });
const ticket = { kind: 'ticket', ticket: { id: 't1', key: 'OXI-4', summary: 'Backup \u202Efails', status: { name: 'Done', category: 'done', color: null } }, updated_at: '2026-01-01T00:00:00Z' };
let component;
beforeEach(() => vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] }));
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
  vi.clearAllMocks();
  vi.useRealTimers();
});
const settle = async (ms = 0) => (await vi.advanceTimersByTimeAsync(ms), flushSync());
async function start(res, props = {}) {
  if (res instanceof Error) api.get.mockRejectedValue(res);
  else api.get.mockResolvedValue(res);
  component = mount(MentionedIn, { target: document.body, props: { path: '/pages/x/backlinks', project: 'p', ...props } });
  await settle();
}
const rows = () => [...document.querySelectorAll('li a')].map((a) => [a.getAttribute('href'), a.textContent.replace(/\s+/g, ' ').trim()]);

it('lists pages with their place and issues with their status', async () => {
  await start({ items: [{ kind: 'page', page: page('g1', 'Restore'), updated_at: '2026-01-02T00:00:00Z' }, ticket], next_cursor: null });
  expect(document.querySelector('h2').textContent).toBe('Mentioned in');
  expect(rows()).toEqual([
    ['/projects/OPS/pages/g1', 'Restore Operations'],
    ['/issues/OXI-4', 'OXI-4 Backup fails Done'],
  ]);
  expect(document.querySelector('button')).toBeNull();
});

it('takes the plain cards of an issue’s pages', async () => {
  await start({ items: [page('g1')], next_cursor: null }, { path: '/issues/OXI-1/pages', level: 3 });
  expect(document.querySelector('h3')).not.toBeNull();
  expect(rows()).toEqual([['/projects/OPS/pages/g1', 'Page g1 Operations']]);
});

it('is not there when nothing mentions it, or nobody can say', async () => {
  await start({ items: [], next_cursor: null });
  expect(document.body.textContent.trim()).toBe('');
  unmount(component);
  await start(new Error('offline'));
  expect(document.body.textContent.trim()).toBe('');
});

it('shows more on request and moves the focus to the first of them', async () => {
  await start({ items: [page('g1')], next_cursor: 'c1' });
  api.get.mockResolvedValue({ items: [page('g1'), page('g2')], next_cursor: null });
  document.querySelector('button').click();
  await settle();
  expect(api.get).toHaveBeenLastCalledWith('/pages/x/backlinks?limit=10&cursor=c1', expect.anything());
  // One that changed meanwhile comes again: it is listed once.
  expect(rows().map((r) => r[0])).toEqual(['/projects/OPS/pages/g1', '/projects/OPS/pages/g2']);
  expect(document.activeElement.getAttribute('href')).toBe('/projects/OPS/pages/g2');
  expect(document.querySelector('button')).toBeNull();
});

it('keeps what it lists when more cannot be loaded, and says so', async () => {
  await start({ items: [page('g1')], next_cursor: 'c1' });
  api.get.mockRejectedValue(new Error('offline'));
  document.querySelector('button').click();
  await settle();
  expect(rows()).toHaveLength(1);
  expect(document.querySelector('[role=alert]').textContent).toContain('didn’t load');
  expect(document.querySelector('button').textContent.trim()).toBe('Show more');
});

it('looks again once after a burst of changes to texts, and not for others', async () => {
  await start({ items: [], next_cursor: null });
  handler({ kind: 'issue.updated', data: { fields: ['priority'] } });
  handler({ kind: 'board.card_moved', data: {} });
  await settle(5000);
  expect(api.get).toHaveBeenCalledTimes(1);
  api.get.mockResolvedValue({ items: [ticket], next_cursor: null });
  handler({ kind: 'issue.updated', data: { fields: ['description'] } });
  handler({ kind: 'page.updated', data: {} });
  handler({ kind: 'comment.created', data: {} });
  await settle(5000);
  expect(api.get).toHaveBeenCalledTimes(2);
  expect(rows()).toHaveLength(1);
});

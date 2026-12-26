// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), post: vi.fn(async () => {}) } }));
const { api } = await import('../lib/api.js');
const { default: RecentlyViewed } = await import('./RecentlyViewed.svelte');

const issue = { id: 'i1', key: 'OXI-4', summary: 'Backup fails', type: { name: 'Bug', icon: 'bug', color: '#d9594f' }, status: { name: 'To Do', category: 'todo', color: null } };
const page = { id: 'g1', short_id: 'p4x8w2nc', title: 'Backups', path: '/projects/OPS/pages/backups-p4x8w2nc', project: { id: 'p', key: 'OPS', name: 'Operations' }, space: null, ancestors: [{ id: 'r', title: 'Runbooks' }] };
let component;
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
});
async function start(res) {
  api.get.mockResolvedValue(res);
  component = mount(RecentlyViewed, { target: document.body });
  await vi.waitFor(() => (flushSync(), expect(document.querySelector('ul, .empty')).not.toBeNull()));
}

it('lists issues and pages in the order you opened them', async () => {
  await start({ items: [issue], pages: [page], order: ['g1', 'gone', 'i1'] });
  expect([...document.querySelectorAll('a')].map((a) => [a.getAttribute('href'), a.textContent.replace(/\s+/g, ' ').trim()])).toEqual([
    ['/projects/OPS/pages/backups-p4x8w2nc', 'Backups Operations / Runbooks'],
    ['/issues/OXI-4', 'OXI-4 Backup fails To Do'],
  ]);
});

it('says what will be here', async () => {
  await start({ items: [], pages: [], order: [] });
  expect(document.querySelector('.empty').textContent).toContain('Issues and pages you open');
});

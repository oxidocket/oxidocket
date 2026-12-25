// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), post: vi.fn(), list: vi.fn(async () => []) } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { api } = await import('../lib/api.js');
const { projects } = await import('../state/projects.svelte.js');
const { pageTree } = await import('../state/pageTrees.svelte.js');
const { pageUi } = await import('./actions.svelte.js');
const { default: MoveDialog } = await import('./MoveDialog.svelte');

const node = (id, parent_id, title) => ({ id, short_id: `${id}2345678`, parent_id, rank: id, title, slug: id, updated_at: '2026-01-01T00:00:00Z' });
let component;
let n = 0;
async function open({ isAdmin }) {
  const key = `M${++n}`;
  projects.items = [key, 'OPS'].map((k) => ({ id: k, key: k, name: k, my_role: 'member', is_archived: false, pages_enabled: true }));
  api.get.mockResolvedValue([node('a', null, 'Guide'), node('b', 'a', 'Install'), node('c', null, 'Notes')]);
  const home = { base: { project: key }, ref: key, name: 'Team', store: pageTree(key), canEdit: true, mayWrite: true, isAdmin, project: key };
  await home.store.load();
  component = mount(MoveDialog, { target: document.body, props: { home } });
  pageUi.moving = { id: 'a', title: 'Guide' };
  flushSync();
  await vi.waitFor(() => (flushSync(), expect(places().length).toBeGreaterThan(0)));
}
const places = () => [...document.querySelectorAll('[aria-label=Places] [role=option]')].map((o) => o.textContent.trim());
beforeEach(() => {
  HTMLDialogElement.prototype.showModal ??= function () { this.open = true; };
  HTMLDialogElement.prototype.close ??= function () { this.open = false; };
});
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
});

it('offers every place but the page itself and what is below it', async () => {
  await open({ isAdmin: true });
  expect(places()).toEqual(['Top level', 'Notes']);
});
it('offers other projects to project admins', async () => {
  await open({ isAdmin: true });
  expect(document.body.textContent).toContain('Project');
  expect(document.body.textContent).not.toContain('Only project admins');
});
it('says to others that it takes an admin, instead of offering what fails', async () => {
  await open({ isAdmin: false });
  expect(document.body.textContent).toContain('Only project admins can move pages to another project.');
  expect(document.body.textContent).not.toContain('OPS');
});
it('moves the page to the place you choose', async () => {
  await open({ isAdmin: true });
  api.post.mockResolvedValue({});
  [...document.querySelectorAll('[role=option]')].find((o) => o.textContent.includes('Notes')).click();
  flushSync();
  [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Move here').click();
  await vi.waitFor(() => expect(api.post).toHaveBeenCalledWith('/pages/a/move', expect.objectContaining({ parent_id: 'c' })));
  await vi.waitFor(() => (flushSync(), expect(pageUi.moving).toBeNull()));
});

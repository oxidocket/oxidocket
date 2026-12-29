// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), post: vi.fn(), list: vi.fn(async () => []) } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { api, ApiError } = await import('../lib/api.js');
const { toasts } = await import('../state/toasts.svelte.js');
const { projects } = await import('../state/projects.svelte.js');
const { pageTree } = await import('../state/pageTrees.svelte.js');
const { session } = await import('../state/session.svelte.js');
const { adoptSpace, resetSpaces } = await import('../state/spaces.svelte.js');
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
  toasts.items = [];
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
it('says inside the dialog why it failed, until you try again', async () => {
  await open({ isAdmin: true });
  const press = () => [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Move here').click();
  const alert = () => document.querySelector('dialog [role=alert]')?.textContent ?? '';
  document.querySelectorAll('[role=option]')[1].click();
  flushSync();
  api.post.mockRejectedValueOnce(new ApiError(409, { status: 409, detail: 'the place is gone' }));
  press();
  await vi.waitFor(() => (flushSync(), expect(alert()).toMatch(/the place is gone/i)));
  const select = document.querySelector('dialog select');
  select.value = 'OPS';
  select.dispatchEvent(new Event('change', { bubbles: true }));
  flushSync();
  expect(alert()).toBe('');
  await vi.waitFor(() => (flushSync(), expect(places().length).toBeGreaterThan(0)));
  api.post.mockRejectedValueOnce(new ApiError(403, { status: 403, detail: 'no' }));
  press();
  await vi.waitFor(() => (flushSync(), expect(alert()).toContain('This takes an admin of')));
  // A toast would sit behind the backdrop.
  expect(toasts.items).toEqual([]);
  expect(document.querySelector('dialog').open).toBe(true);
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

describe('personal projects', () => {
  const ada = { id: 'a', username: 'ada', display_name: 'Ada' };
  const space = (more = {}) => ({ id: 's1', name: 'ada', owner: ada, visibility: 'private', my_role: 'admin', shared_with_me: false, read_only: null, access_expires_at: null, ...more });
  afterEach(() => resetSpaces());

  it('are places to move to, by their id', async () => {
    session.user = ada;
    adoptSpace(space());
    await open({ isAdmin: true });
    const select = document.querySelector('dialog select');
    expect([...select.options].map((o) => o.textContent.trim())).toContain('My personal project');
    select.value = [...select.options].find((o) => o.textContent.trim() === 'My personal project').value;
    select.dispatchEvent(new Event('change', { bubbles: true }));
    await vi.waitFor(() => (flushSync(), expect(places().length).toBeGreaterThan(0)));
    api.post.mockRejectedValueOnce(new ApiError(403, { status: 403, detail: 'no' }));
    [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Move here').click();
    await vi.waitFor(() => (flushSync(), expect(document.querySelector('dialog [role=alert]')?.textContent).toMatch(/This takes an admin of M\d+ who can also write in your personal project/)));
    expect(api.post.mock.calls.at(-1)[1]).toMatchObject({ project: 's1' });
  });
});

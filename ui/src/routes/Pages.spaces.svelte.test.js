// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The page screens in a personal space: whose it is, and what they say when
// there is none, it was renamed, or an administrator's hour is over.
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(), post: vi.fn(), patch: vi.fn(), delete: vi.fn() } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { fakeLayout } = await import('../editor/testing.js');
const { api, ApiError } = await import('../lib/api.js');
const { crumbsFor, documentTitle, titleSettled } = await import('../shell/crumbs.js');
const { nav, page: shellPage } = await import('../state/nav.svelte.js');
const { session } = await import('../state/session.svelte.js');
const { loadSpaces, resetSpaces } = await import('../state/spaces.svelte.js');
const { default: Pages } = await import('./Pages.svelte');

const ada = { id: 'a', username: 'ada', display_name: 'Ada Lovelace' };
const grace = { id: 'g', username: 'grace', display_name: 'Grace Hopper' };
let space;
let component;
beforeEach(() => {
  fakeLayout();
  localStorage.clear();
  resetSpaces();
  session.user = ada;
  space = { id: 's1', name: 'ada', owner: ada, visibility: 'private', my_role: 'admin', shared_with_me: false, read_only: null, access_expires_at: null };
  Object.assign(shellPage, { title: '', project: '', projectKey: '', space: '', missing: false });
  api.list.mockImplementation(async (path) => (path.startsWith('/spaces') && space ? [{ ...space }] : []));
  api.get.mockImplementation(async (path) => {
    if (path.startsWith('/spaces/')) {
      if (space && (space.name === path.slice(8).toLowerCase() || space.was === path.slice(8))) return { ...space };
      throw new ApiError(404, { type: 'not_found', status: 404, detail: 'no such space' });
    }
    return [];
  });
});
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
});
function open(name, query = {}) {
  const path = `/u/${name}`;
  history.replaceState(null, '', path);
  Object.assign(nav, { route: { name: 'page' }, path, params: { space: name }, query });
  component = mount(Pages, { target: document.body, props: { params: { space: name }, query } });
}
const text = () => (flushSync(), document.body.textContent.replace(/\s+/g, ' '));
const titled = (t) => vi.waitFor(() => (flushSync(), expect([titleSettled(nav, shellPage), documentTitle(crumbsFor(nav, shellPage))]).toEqual([true, t])));
const shows = (t) => vi.waitFor(() => expect(text()).toContain(t));

it('is the outline of a project, with whose space it is above', async () => {
  open('ada');
  await shows('My space');
  await shows('Only you can read this');
  await shows('Write your first page');
  expect(crumbsFor(nav, shellPage).map((c) => c.label)).toEqual(['Spaces', 'My space']);
});

// An effect that ran into itself would end the test run with an error.
it('follows a renamed space, once', async () => {
  space.was = 'countess';
  open('countess');
  await vi.waitFor(() => (flushSync(), expect(location.pathname).toBe('/u/ada')));
  await shows('My space');
});

it('says that a space is missing without saying more', async () => {
  open('grace');
  await shows('No space called grace');
});

it('invites you to create yours', async () => {
  space = null;
  await loadSpaces();
  open('ada');
  await shows('You have no personal space yet');
  expect(document.querySelector('a[href="/u"]').textContent).toContain('Create my space');
  await titled('My space – Spaces – OxiDocket');
});

it('tells an administrator that they are reading, for how long, and when it is over', async () => {
  Object.assign(space, { owner: grace, name: 'grace', my_role: 'viewer', access_expires_at: new Date(Date.now() + 30 * 60_000 + 5000).toISOString() });
  open('grace');
  await shows('You opened this space as an administrator, and Grace Hopper was told.');
  await shows('30 minutes left');
  expect(text().match(/administrator/g)).toHaveLength(1);
  expect(text()).not.toContain('New page');
});

it('says when the hour is over, and where to ask again', async () => {
  Object.assign(space, { owner: grace, name: 'grace', my_role: 'viewer', access_expires_at: new Date(Date.now() + 300).toISOString() });
  open('grace');
  await shows('Less than a minute left');
  space = null;
  await vi.waitFor(() => expect(text()).toContain('Your hour in this space is over'), 4000);
  await titled('grace’s space – Spaces – OxiDocket');
  expect(document.querySelector('a[href="/admin/spaces"]')).toBeTruthy();
});

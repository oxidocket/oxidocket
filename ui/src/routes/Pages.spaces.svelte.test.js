// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The page screens in a personal space: whose it is, and what they say when
// there is none, it was renamed, or an administrator's hour is over.
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(), post: vi.fn(), patch: vi.fn(), delete: vi.fn() } }));
const listeners = new Set();
const subscribed = [];
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: (topics, fn) => (subscribed.push(topics), listeners.add(fn), () => listeners.delete(fn)) }, liveState: { status: 'live' } }));

const { fakeLayout } = await import('../editor/testing.js');
const { api, ApiError } = await import('../lib/api.js');
const { noteServerTime } = await import('../lib/clock.js');
const { crumbsFor, documentTitle, titleSettled } = await import('../shell/crumbs.js');
const { issueUi } = await import('../state/issueUi.svelte.js');
const { nav, page: shellPage } = await import('../state/nav.svelte.js');
const { session } = await import('../state/session.svelte.js');
const { loadSpaces, resetSpaces } = await import('../state/spaces.svelte.js');
const { default: Pages } = await import('./Pages.svelte');

const ada = { id: 'a', username: 'ada', display_name: 'Ada Lovelace' };
const grace = { id: 'g', username: 'grace', display_name: 'Grace Hopper' };
let space;
let component;
beforeEach(() => {
  vi.clearAllMocks();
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
  await shows('My personal project');
  await shows('Only you can read this');
  await shows('Write your first page');
  // Asks once, and once more for each change, on the same subscription.
  const before = subscribed.length;
  for (const times of [1, 2, 3]) {
    for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 10));
    flushSync();
    expect(api.get.mock.calls.filter(([p]) => p === '/spaces/ada')).toHaveLength(times);
    for (const tell of [...listeners]) tell({ kind: 'space.updated', data: { space_id: 's1' } });
  }
  expect(subscribed.length).toBe(before);
  expect(crumbsFor(nav, shellPage).map((c) => c.label)).toEqual(['Projects', 'My personal project']);
});

// An effect that ran into itself would end the test run with an error.
it('follows a renamed space, once', async () => {
  space.was = 'countess';
  open('countess');
  await vi.waitFor(() => (flushSync(), expect(location.pathname).toBe('/u/ada')));
  await shows('My personal project');
});

it('says that a space is missing without saying more', async () => {
  open('grace');
  await shows('No personal project called grace');
});

it('invites you to create yours', async () => {
  space = null;
  await loadSpaces();
  open('ada');
  await shows('You have no personal project yet');
  expect(document.querySelector('a[href="/projects?new=personal"]').textContent).toContain('Create my personal project');
  await titled('My personal project – Projects – OxiDocket');
});

it('tells an administrator that they are reading, for how long, and when it is over', async () => {
  Object.assign(space, { owner: grace, name: 'grace', my_role: 'viewer', access_expires_at: new Date(Date.now() + 30 * 60_000 + 5000).toISOString() });
  open('grace');
  await shows('You opened this personal project as an administrator, and Grace Hopper was told.');
  await shows('30 minutes left');
  expect(text().match(/administrator/g)).toHaveLength(1);
  expect(text()).not.toContain('New page');
});

it('says when the hour is over, and where to ask again', async () => {
  Object.assign(space, { owner: grace, name: 'grace', my_role: 'viewer', access_expires_at: new Date(Date.now() + 300).toISOString() });
  open('grace');
  await shows('Less than a minute left');
  space = null;
  await vi.waitFor(() => expect(text()).toContain('Your hour in this personal project is over'), 4000);
  await titled('grace’s personal project – Projects – OxiDocket');
  expect(document.querySelector('a[href="/admin/spaces"]')).toBeTruthy();
});

it('asks now and then, not all the time, when it should be over but is not', async () => {
  vi.useFakeTimers();
  try {
    Object.assign(space, { owner: grace, name: 'grace', my_role: 'viewer', access_expires_at: new Date(Date.now() - 60_000).toISOString() });
    open('grace');
    await vi.advanceTimersByTimeAsync(100);
    const asked = () => api.get.mock.calls.filter(([p]) => p === '/spaces/grace').length;
    const before = asked();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(asked() - before).toBe(1);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(asked() - before).toBe(3);
  } finally {
    vi.useRealTimers();
  }
});

it('counts the hour by the clock of the server', async () => {
  const server = Date.now() - 45 * 60_000;
  noteServerTime(new Date(server).toUTCString(), Date.now());
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    Object.assign(space, { owner: grace, name: 'grace', my_role: 'viewer', access_expires_at: new Date(server + 30 * 60_000 + 5000).toISOString() });
    open('grace');
    await shows('30 minutes left');
    // And goes on counting by it.
    await vi.advanceTimersByTimeAsync(5 * 60_000);
    expect(text()).toContain('25 minutes left');
  } finally {
    vi.useRealTimers();
    noteServerTime(new Date().toUTCString(), Date.now());
  }
});

it('shows its settings to nobody but the owner', async () => {
  open('ada', { view: 'settings' });
  await shows('Sharing and settings');
  unmount(component);
  resetSpaces();
  Object.assign(space, { owner: grace, name: 'grace', my_role: 'member', shared_with_me: true });
  open('grace', { view: 'settings' });
  await shows('Personal project of Grace Hopper');
  expect(text()).not.toContain('Sharing and settings');
});

it('does not say that only you can read it when it does not know', async () => {
  const answer = api.get.getMockImplementation();
  api.get.mockImplementation(async (path) => {
    if (path.endsWith('/members')) throw new ApiError(500, { status: 500 });
    return answer(path);
  });
  open('ada');
  await shows('Only you and people you choose can read this');
  expect(text()).not.toContain('Only you can read this');
});

it('is no place for the commands of the project you were in', async () => {
  issueUi.contextProject = 'ONE';
  open('ada');
  await shows('My personal project');
  expect(issueUi.contextProject).toBe('');
});

it('lets the owner export the space, also while spaces are switched off', async () => {
  const heading = () => document.querySelector('h1')?.textContent;
  const exports = () => [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Export your personal project');
  open('ada', { view: 'settings' });
  await shows('Export your personal project');
  expect(heading()).toBe('Sharing and settings');
  expect(exports().closest('fieldset')).toBeNull();
  Object.assign(space, { my_role: 'viewer', read_only: 'switched_off' });
  for (const tell of [...listeners]) tell({ kind: 'settings.updated', data: {} });
  await shows('Personal projects are switched off here. You can still read yours');
  expect(heading()).toBe('Your personal project');
  expect(exports().disabled).toBe(false);
  expect(text()).not.toContain('Who can read it');
});

it('offers nobody else an export', async () => {
  session.user = grace;
  Object.assign(space, { my_role: 'viewer', read_only: 'no_owner' });
  open('ada', { view: 'settings' });
  await shows('Personal project of Ada Lovelace');
  expect(text()).not.toContain('Export your personal project');
});

it('ends writing for the owner when spaces are switched off, and says so', async () => {
  open('ada', { view: 'new' });
  await vi.waitFor(() => (flushSync(), expect(document.querySelector('.editor')).not.toBeNull()));
  Object.assign(space, { my_role: 'viewer', read_only: 'switched_off' });
  for (const tell of [...listeners]) tell({ kind: 'settings.updated', data: {} });
  await shows('Personal projects are switched off here. You can still read yours');
  expect(document.querySelector('.editor')).toBeNull();
});

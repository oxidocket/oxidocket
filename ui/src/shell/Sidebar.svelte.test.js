// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The project in view is always in the sidebar, with its pages.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { fakeLayout } from '../editor/testing.js';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), post: vi.fn(), patch: vi.fn(), delete: vi.fn(), list: vi.fn(async () => []) } }));
const listeners = new Set();
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: (topics, fn) => (listeners.add(fn), () => listeners.delete(fn)) }, liveState: { status: 'live' } }));

const { api, ApiError } = await import('../lib/api.js');
const { pageUi } = await import('../pages/actions.svelte.js');
const { pageTree } = await import('../state/pageTrees.svelte.js');
const { projectMeta } = await import('../state/projectMeta.svelte.js');
const { nav } = await import('../state/nav.svelte.js');
const { projects } = await import('../state/projects.svelte.js');
const { instance } = await import('../state/instance.svelte.js');
const { session } = await import('../state/session.svelte.js');
const { resetSpaces } = await import('../state/spaces.svelte.js');
const { default: Sidebar } = await import('./Sidebar.svelte');

const project = (key, more = {}) => ({ id: key, key, name: `Project ${key}`, color: '#888888', is_archived: false, my_role: 'member', tickets_enabled: false, pages_enabled: true, ...more });
let component;
beforeEach(async () => {
  fakeLayout();
  localStorage.clear();
  projects.status = 'ready';
  projects.items = [...Array.from({ length: 10 }, (_, i) => project(`P${i}`)), project('OLD', { is_archived: true })];
  api.get.mockImplementation(async (path) => (/^\/projects\/\w+\/pages$/.test(path) ? [{ id: 'x', short_id: 'x2345678', parent_id: null, rank: '1', title: 'Install', slug: 'install', updated_at: '2026-01-01T00:00:00Z' }] : /^\/projects\/\w+$/.test(path) ? project(path.split('/')[2]) : []));
});
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
  pageUi.openId = null;
});
async function reading(key) {
  Object.assign(nav, { route: { name: 'page' }, path: `/projects/${key}/pages/install-x2345678`, params: { key, path: 'install-x2345678' }, query: {} });
  pageUi.openId = 'x';
  await pageTree(key).load();
  component = mount(Sidebar, { target: document.body });
  flushSync();
}
const listed = () => [...document.querySelectorAll('.nav-item.project[href^="/projects/"]')].map((a) => a.querySelector('.key').textContent);

describe('the project in view', () => {
  it.each(['P2', 'P9', 'OLD'])('is listed with its pages (%s)', async (key) => {
    await reading(key);
    expect(listed().filter((k) => k === key)).toHaveLength(1);
    expect(document.querySelector(`a.board[href="/projects/${key}/pages"]`)).not.toBeNull();
    expect(document.querySelector('[role=treeitem][aria-current=page]')?.getAttribute('aria-label')).toBe('Install');
    // The others stay where they are.
    expect(listed().slice(0, 8)).toEqual(['P0', 'P1', 'P2', 'P3', 'P4', 'P5', 'P6', 'P7']);
    expect(listed()).toHaveLength(key === 'P2' ? 8 : 9);
  });
  it('is listed also when the list of projects does not have it', async () => {
    projects.items = projects.items.slice(0, 2);
    await projectMeta('FAR').load();
    projects.items = projects.items.slice(0, 2);
    await reading('FAR');
    expect(listed()).toEqual(['P0', 'P1', 'FAR']);
  });
  it('disappears again when your access ends, although you are still on its screen', async () => {
    projects.items = projects.items.slice(0, 2);
    await reading('SECRET');
    await projectMeta('SECRET').load();
    flushSync();
    expect(listed()).toEqual(['P0', 'P1', 'SECRET']);
    const get = api.get.getMockImplementation();
    api.get.mockImplementation(async (path) => { if (path.startsWith('/projects/SECRET')) throw new ApiError(404, { status: 404 }); return get(path); });
    api.list.mockResolvedValueOnce(projects.items);
    await projectMeta('SECRET').load({ force: true });
    flushSync();
    expect(listed()).toEqual(['P0', 'P1']);
    // And it is back when you may see it again.
    api.get.mockImplementation(get);
    await projectMeta('SECRET').load({ force: true });
    flushSync();
    expect(listed()).toContain('SECRET');
  });
  it.each(['member.added', 'member.updated', 'member.removed', 'resync'])('follows your memberships (%s)', async (kind) => {
    session.user = { id: 'a', username: 'ada' };
    await reading('P1');
    api.list.mockImplementation(async (path) => (path.startsWith('/projects') ? [project('P1'), project('NEW')] : []));
    for (const tell of [...listeners]) tell({ kind, data: { user_id: 'a' } });
    await vi.waitFor(() => (flushSync(), expect(listed()).toEqual(['P1', 'NEW'])));
    session.user = null;
  });
  it('says when it is archived', async () => {
    await reading('OLD');
    expect([...document.querySelectorAll('.nav-item.project')].at(-1).textContent).toContain('Archived');
  });
});

describe('personal projects', () => {
  const ada = { id: 'a', username: 'ada', display_name: 'Ada' };
  const bob = { id: 'b', username: 'bob', display_name: 'Bob' };
  const space = (more = {}) => ({ id: 's1', name: 'ada', owner: ada, visibility: 'private', my_role: 'admin', shared_with_me: false, read_only: null, access_expires_at: null, ...more });
  const links = () => (flushSync(), [...document.querySelectorAll('a[href^="/u/"], a[href*="new=personal"]')].map((a) => [...a.querySelectorAll('.label, .key')].map((e) => e.textContent).concat(a.getAttribute('href')).join(' ')));
  async function start(...items) {
    resetSpaces();
    session.user = ada;
    api.list.mockImplementation(async (path) => (path.startsWith('/spaces') ? items : projects.items));
    Object.assign(nav, { route: { name: 'home' }, path: '/', params: {}, query: {} });
    component = mount(Sidebar, { target: document.body });
    await vi.waitFor(() => expect(links().length).toBeGreaterThan(0));
  }
  afterEach(() => {
    instance.personal_spaces_enabled = true;
    session.user = null;
    resetSpaces();
  });
  it('lists yours first, then those shared with you', async () => {
    await start(space({ id: 's2', name: 'bob', owner: bob, my_role: 'viewer', shared_with_me: true }), space());
    expect(links().map((l) => l.split(' ').at(-1))).toEqual(['/u/ada', '/u/bob']);
    expect(links()).toEqual(['My personal project /u/ada', 'bob Personal /u/bob']);
  });
  it('is part of the list of projects, after those of teams', async () => {
    await start(space());
    const section = document.querySelector('a[href="/u/ada"]').closest('ul');
    expect([...section.querySelectorAll(':scope > li > a')].map((a) => a.getAttribute('href')).slice(-2)).toEqual(['/projects/P7', '/u/ada']);
    expect(document.querySelectorAll('.section')).toHaveLength(1);
    expect(document.querySelector('.more').textContent).toBe('All 11 projects');
  });
  it('follows a rename, also of one that is shared with you', async () => {
    const shared = { id: 's2', owner: bob, my_role: 'viewer', shared_with_me: true };
    await start(space(), space({ ...shared, name: 'bob' }));
    api.list.mockImplementation(async () => [space(), space({ ...shared, name: 'robert' })]);
    for (const tell of [...listeners]) tell({ kind: 'space.updated', data: { space_id: 's2' } });
    await vi.waitFor(() => expect(links().map((l) => l.split(' ').at(-1))).toEqual(['/u/ada', '/u/robert']));
  });
  it('offers to create one, unless they are switched off', async () => {
    await start();
    expect(links()).toEqual(['Create my personal project /projects?new=personal']);
    instance.personal_spaces_enabled = false;
    expect(links()).toEqual([]);
  });
});

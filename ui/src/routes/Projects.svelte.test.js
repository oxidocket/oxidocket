// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The list of projects: those of teams, your personal one, and those of others.
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { modelModals } from '../components/__fixtures__/modal.js';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(), delete: vi.fn() } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { api } = await import('../lib/api.js');
const { answerConfirm, confirmState } = await import('../state/confirm.svelte.js');
const { instance } = await import('../state/instance.svelte.js');
const { nav } = await import('../state/nav.svelte.js');
const { resetProjects } = await import('../state/projects.svelte.js');
const { session } = await import('../state/session.svelte.js');
const { resetSpaces } = await import('../state/spaces.svelte.js');
const { toasts } = await import('../state/toasts.svelte.js');
const { default: Projects } = await import('./Projects.svelte');

const of = (name, more = {}) => ({ id: name, name, owner: { id: `o-${name}`, username: name, display_name: `${name} Person` }, visibility: 'private', my_role: 'viewer', shared_with_me: true, read_only: null, access_expires_at: null, updated_at: '2026-01-01T00:00:00Z', ...more });
const team = { id: 't', key: 'OXI', name: 'OxiDocket', color: '#888888', visibility: 'internal', is_archived: false, my_role: 'member', updated_at: '2026-01-01T00:00:00Z' };
let teams;
let personal;
let everyones;
let component;
beforeEach(() => {
  modelModals();
  resetSpaces();
  resetProjects();
  session.user = { id: 'a', username: 'ada', display_name: 'Ada' };
  teams = [team];
  personal = [];
  everyones = [];
  history.replaceState(null, '', '/projects');
  nav.path = '/projects';
  api.list.mockImplementation(async (path) => (path.startsWith('/spaces') ? [...personal] : teams));
  api.get.mockImplementation(async (path) => (path.startsWith('/spaces?') ? { items: everyones.filter((s) => s.name.includes(new URLSearchParams(path.split('?')[1]).get('q') ?? '')), next_cursor: null } : { available: true }));
  api.delete.mockImplementation(async (path) => void (personal = personal.filter((s) => !path.includes(`/${s.id}/`))));
});
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
  instance.personal_spaces_enabled = true;
  toasts.items = [];
});
const mine = (more = {}) => of('ada', { owner: session.user, my_role: 'admin', shared_with_me: false, ...more });
const start = (query = {}) => (component = mount(Projects, { target: document.body, props: { query } }));
const rows = () => (flushSync(), [...document.querySelectorAll('tbody tr:not(.sk)')].map((r) => r.querySelector('.name a')?.getAttribute('href')));
const lists = (...hrefs) => vi.waitFor(() => expect(rows()).toEqual(hrefs));
const text = () => (flushSync(), document.body.textContent.replace(/\s+/g, ' '));
const createMine = () => (flushSync(), document.querySelector('.page-header a[href="/projects?new=personal"]'));
const dialog = () => (flushSync(), document.querySelector('dialog[open]')?.textContent ?? '');

it('lists personal projects with the others, marked as such and without a key', async () => {
  personal = [mine(), of('grace')];
  everyones = [of('grace'), of('linus', { visibility: 'internal', shared_with_me: false })];
  start();
  await lists('/projects/OXI', '/u/ada', '/u/grace', '/u/linus');
  const [oxi, ada, grace] = [...document.querySelectorAll('tbody tr')];
  expect(ada.textContent).toContain('My personal project');
  expect(grace.querySelector('.name-cell').textContent).toContain('Personal');
  expect(oxi.querySelector('.name-cell').textContent).not.toContain('Personal');
  expect([ada, oxi, grace].map((r) => r.querySelector('.c-key').textContent)).toEqual(['', 'OXI', '']);
  expect(grace.querySelector('.c-vis').textContent).toBe('Chosen people');
  expect(text()).toContain('4 projects');
  expect(createMine()).toBeNull();
});

it('finds those of others by the search of the server', async () => {
  everyones = [of('grace', { visibility: 'internal', shared_with_me: false }), of('linus', { visibility: 'internal', shared_with_me: false })];
  start();
  await lists('/projects/OXI', '/u/grace', '/u/linus');
  const field = document.querySelector('input[type=search]');
  field.value = 'linus';
  field.dispatchEvent(new Event('input', { bubbles: true }));
  await vi.waitFor(() => expect(api.get).toHaveBeenCalledWith('/spaces?limit=50&q=linus'));
  await lists('/u/linus');
});

it('does not call it your first project when a personal one is there', async () => {
  teams = [];
  personal = [of('grace')];
  start();
  await lists('/u/grace');
  expect(text()).not.toContain('Start your first project');
  unmount(component);
  resetSpaces();
  personal = [];
  start();
  await vi.waitFor(() => expect(text()).toContain('Start your first project'));
  expect(createMine()).not.toBeNull();
});

it('opens the dialog for your own when the address asks for it', async () => {
  start({ new: 'personal' });
  await vi.waitFor(() => expect(dialog()).toContain('Create your personal project'));
});

it('says so instead when personal projects are switched off', async () => {
  instance.personal_spaces_enabled = false;
  start({ new: 'personal' });
  await vi.waitFor(() => expect(toasts.items.map((t) => t.message)).toEqual(['Personal projects are switched off here. An administrator can switch them on.']));
  expect(dialog()).toBe('');
  expect(createMine()).toBeNull();
});

it('is where the old list of personal projects leads', async () => {
  history.replaceState(null, '', '/u');
  nav.path = '/u';
  start();
  await vi.waitFor(() => (flushSync(), expect(location.pathname).toBe('/projects')));
});

it('keeps the place of the keyboard after leaving a personal project', async () => {
  personal = [of('grace'), of('linus')];
  start();
  for (const left of [1, 0]) {
    await vi.waitFor(() => (flushSync(), expect(document.querySelectorAll('button.aside')).toHaveLength(left + 1)));
    const button = document.querySelector('button.aside');
    button.focus();
    button.click();
    await vi.waitFor(() => expect(confirmState.request).not.toBeNull());
    answerConfirm(true);
    await vi.waitFor(() => (flushSync(), expect(document.querySelectorAll('button.aside')).toHaveLength(left)));
    await vi.waitFor(() => expect(document.activeElement?.textContent).toBe('Projects'));
  }
});

it('leads you to the export of yours while personal projects are switched off', async () => {
  instance.personal_spaces_enabled = false;
  personal = [mine({ read_only: 'switched_off', my_role: 'viewer' })];
  start();
  await vi.waitFor(() => (flushSync(), expect(document.querySelector('a[href="/u/ada?view=settings"]')?.textContent).toContain('Export…')));
  expect(text()).toContain('you can only read it');
});

it('says when personal projects did not load, and still shows the others', async () => {
  api.get.mockRejectedValue(new Error('down'));
  start();
  await lists('/projects/OXI');
  await vi.waitFor(() => expect(text()).toContain('Some personal projects didn’t load.'));
});

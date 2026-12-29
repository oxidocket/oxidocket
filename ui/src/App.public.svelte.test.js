// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// What someone sees who is not signed on, or who has no access to a project:
// what is public, and otherwise the way to sign on.
import { mount, unmount } from 'svelte';
import { afterEach, beforeAll, beforeEach, expect, it, vi } from 'vitest';
import { modelModals } from './components/__fixtures__/modal.js';

vi.mock('./lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(), post: vi.fn(async () => {}), patch: vi.fn(), delete: vi.fn() } }));
vi.mock('./state/live.svelte.js', () => ({ live: { subscribe: () => () => {}, resume() {} }, liveState: { status: 'live' } }));

const { api, ApiError } = await import('./lib/api.js');
const { default: App } = await import('./App.svelte');
const { nav, navigate } = await import('./state/nav.svelte.js');
const { endSession, session } = await import('./state/session.svelte.js');

const at = '2026-01-02T03:04:05Z';
const kind = { type: { id: 't', name: 'Task', icon: 'check', color: '#888888' }, status: { id: 's', name: 'Open', category: 'todo', color: '#888888' }, priority: 'medium' };
const issue = (n) => ({ key: `PUB-${n}`, project_key: 'PUB', project_name: 'Open Source', summary: `Issue ${n}`, ...kind, labels: ['red'], due_date: null, parent: null, created_at: at, updated_at: at, resolved_at: null });
const node = (id, title, parent) => ({ id, short_id: `k7m2qx9${id}`, parent_id: parent, title, slug: title.toLowerCase(), rank: id, updated_at: at });
const guide = { short_id: 'k7m2qx9a', project_key: 'PUB', project_name: 'Open Source', ancestors: [], title: 'Guide', body: 'How it works', path: '/projects/PUB/pages/guide-k7m2qx9a', updated_at: at, attachments: [] };
let answers;
let app;
let me;
beforeAll(() => {
  modelModals();
  window.matchMedia ??= () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
  window.scrollTo = () => {};
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} });
});
beforeEach(() => {
  me = null;
  answers = {
    '/projects/PUB': { key: 'PUB', name: 'Open Source', description: 'About', color: null, icon: null, issues: true, pages: true },
    '/projects/PUB/issues?limit=50&open=true': { items: [issue(2), issue(1)], next_cursor: null },
    '/issues/PUB-1': { ...issue(1), description: 'It breaks', attachments: [] },
    '/issues/PUB-1/comments': { items: [{ id: 'c', body: 'I see that', created_at: at, edited: true, attachments: [] }], next_cursor: null },
    '/projects/PUB/pages': [node('a', 'Guide', null), node('b', 'Setup', 'a')],
    '/pages/k7m2qx9a': guide,
  };
  api.list.mockResolvedValue([]);
  api.get.mockImplementation(async (path) => {
    if (path === '/auth/session') return { signed_in: !!me, me };
    if (path === '/instance') return { name: 'Acme' };
    const answer = path.startsWith('/public') && answers[path.slice('/public'.length)];
    if (answer) return answer;
    throw new ApiError(404, { status: 404, detail: 'not found' });
  });
  session.status = 'loading';
});
afterEach(() => {
  unmount(app);
  document.body.innerHTML = '';
  vi.clearAllMocks();
});
const open = (path) => {
  Object.assign(nav, { route: null, path: '', query: {} });
  history.replaceState(null, '', path);
  app = mount(App, { target: document.body });
};
const shows = (what) => vi.waitFor(() => expect(document.body.textContent).toContain(what), { timeout: 5000 });
const publicCalls = () => api.get.mock.calls.filter(([path]) => path.startsWith('/public'));

it('shows the open issues of a public project, and one of them with its comments', async () => {
  open('/projects/PUB');
  await shows('Issue 2');
  expect(document.querySelector('h1').textContent).toBe('Open Source');
  expect(document.querySelector('header a[href^="/login"]').getAttribute('href')).toBe('/login?next=%2Fprojects%2FPUB');
  navigate('/issues/PUB-1');
  await shows('I see that');
  expect(document.body.textContent).toContain('It breaks');
  expect(document.querySelector('.comment').textContent).toContain('Team member');
  expect(nav.path).toBe('/issues/PUB-1');
  // A 401 there must sign nobody out.
  expect(publicCalls().every(([, opts]) => opts.auth === false)).toBe(true);
});
it('shows a page and those around it', async () => {
  open('/p/k7m2qx9a');
  await shows('How it works');
  expect([...document.querySelectorAll('nav[aria-label="Pages"] a')].map((a) => a.getAttribute('href'))).toEqual(['/projects/PUB/pages/guide-k7m2qx9a', '/projects/PUB/pages/guide/setup-k7m2qx9b']);
  expect(document.querySelector('[aria-current="page"]').textContent).toBe('Guide');
});
it('shows the pages of a project whose issues are not public', async () => {
  answers['/projects/PUB'].issues = false;
  open('/projects/PUB');
  await shows('Guide');
  expect(document.querySelector('nav[aria-label="Project"]')).toBeNull();
});
it.each(['/projects/SEC', '/issues/SEC-1', '/p/k7m2qx9c', '/projects/SEC/pages/x', '/projects/PUB/settings', '/'])('asks to sign on at %s', async (path) => {
  open(path);
  await vi.waitFor(() => expect(nav.path).toBe('/login'));
  expect(nav.query.next).toBe(path === '/' ? undefined : path);
});
it('says when it did not load, and tries again', async () => {
  const { getMockImplementation } = api.get;
  const works = getMockImplementation.call(api.get);
  api.get.mockImplementation(async (path) => {
    if (path.startsWith('/public')) throw new ApiError(429, { status: 429 });
    return works(path);
  });
  open('/issues/PUB-1');
  await shows('Try again shortly');
  api.get.mockImplementation(works);
  [...document.querySelectorAll('button')].find((b) => b.textContent.includes('Try again')).click();
  await shows('It breaks');
});
it('shows what is public to someone signed on who has no access, and what it said before if there is nothing', async () => {
  me = { id: 'u1', username: 'ada', display_name: 'Ada', is_admin: false, preferences: {} };
  open('/projects/PUB');
  await shows('Issue 2');
  expect(document.body.textContent).toContain('You are not a member of Open Source');
  expect(document.body.textContent).not.toContain('No project called');
  await vi.waitFor(() => expect(document.title).toContain('Open Source'));
  navigate('/projects/SEC');
  await shows('No project called SEC');
  expect(document.body.textContent).not.toContain('You are not a member');
});
it('asks someone whose session ended to sign on, also where something is public', async () => {
  me = { id: 'u1', username: 'ada', display_name: 'Ada', is_admin: false, preferences: {} };
  open('/projects/PUB');
  await shows('Issue 2');
  endSession();
  await vi.waitFor(() => expect(nav.path).toBe('/login'));
});

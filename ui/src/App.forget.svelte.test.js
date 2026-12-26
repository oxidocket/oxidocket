// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The whole app: one person signs out, another signs on in the same tab, and
// nothing of the first one is left. The server never answers the second, so
// whatever shows is what the tab remembers. (lib/forget.test.js finds shared
// state that nobody thought of.)
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeAll, expect, it, vi } from 'vitest';
import { modelModals } from './components/__fixtures__/modal.js';
import { fakeLayout } from './editor/testing.js';

vi.mock('./lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(), post: vi.fn(async () => {}), patch: vi.fn(), delete: vi.fn(), put: vi.fn(async () => {}) } }));
vi.mock('./state/live.svelte.js', () => ({ live: { subscribe: () => () => {}, resume() {} }, liveState: { status: 'live' } }));

const { api } = await import('./lib/api.js');
const { default: App } = await import('./App.svelte');
const { answerConfirm, confirmAction } = await import('./state/confirm.svelte.js');
const { issueUi } = await import('./state/issueUi.svelte.js');
const { mentionResolver, requestMentions } = await import('./state/mentions.svelte.js');
const { navigate } = await import('./state/nav.svelte.js');
const { loadInbox, notifications } = await import('./state/notifications.svelte.js');
const { pageTree } = await import('./state/pageTrees.svelte.js');
const { loadPeople, people } = await import('./state/people.svelte.js');
const { pageUi } = await import('./pages/actions.svelte.js');
const { login, session } = await import('./state/session.svelte.js');
const { signOut } = await import('./state/signOut.js');
const { toast } = await import('./state/toasts.svelte.js');
const { ui } = await import('./state/ui.svelte.js');

/** In everything that only Ada can see. */
const SECRET = 'Zebra';
const ada = { id: 'u1', username: 'ada', display_name: 'Ada', is_admin: false, preferences: {} };
const bob = { id: 'u2', username: 'bob', display_name: 'Bob', is_admin: false, preferences: {} };
const project = { id: 'p1', key: 'ONE', name: `${SECRET} project`, visibility: 'private', color: '#888888', my_role: 'member', is_archived: false, tickets_enabled: true, pages_enabled: true };
const space = (id, name, owner, more) => ({ id, name, owner, visibility: 'private', my_role: 'admin', shared_with_me: false, read_only: null, access_expires_at: null, ...more });
const grace = { id: 'u3', username: 'grace', display_name: `Grace ${SECRET}` };
const spaces = [space('s1', 'zebra-ada', ada), space('s2', 'zebra-grace', grace, { my_role: 'member', shared_with_me: true })];
const issue = { id: 'i1', key: 'ONE-1', project: { id: 'p1', key: 'ONE' }, summary: `${SECRET} issue`, description: '', type: { id: 't1', name: 'Task', icon: 'check', color: '#888888', level: 0 }, status: { id: 's1', name: 'Open', category: 'todo' }, priority: 'low', labels: [], assignee: null, reporter: null, parent: null, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z' };
const pageOf = (title) => ({ id: `x-${title}`, short_id: 'x2345678', parent_id: null, rank: '1', title: `${SECRET} ${title}`, slug: 'x', updated_at: '2026-01-01T00:00:00Z' });

/** The server, as Ada finds it. */
function answer(path) {
  if (path === '/auth/session') return { signed_in: true, me: ada };
  if (path === '/openapi.json') return { paths: { '/api/v1/me': { get: { operationId: 'getMe', summary: 'You', tags: ['me'] } } } };
  if (path === '/me') return ada;
  if (path.startsWith('/spaces?')) return spaces;
  if (path.startsWith('/spaces/')) return spaces.find((s) => path.endsWith(`/${s.name}`));
  if (path.startsWith('/issues/ONE-1/')) return [];
  if (path === '/issues/ONE-1') return issue;
  if (/^\/projects\/s\d\/pages$/.test(path)) return [pageOf('diary')];
  if (/\/pages$/.test(path)) return [pageOf('plan')];
  if (path.startsWith('/projects?')) return [project];
  if (path === '/projects/ONE') return project;
  if (/\/mentionable/.test(path) || path.startsWith('/users')) return [grace];
  if (/\/workflow$/.test(path)) return { statuses: [{ id: 's1', name: `${SECRET} status`, category: 'todo', position: 0 }], transitions: [], restricted: false, version: 1 };
  if (/\/issue-types$/.test(path)) return [{ id: 't1', name: `${SECRET} type`, icon: 'check', color: '#888888', level: 0 }];
  if (/\/boards$/.test(path)) return [{ id: 'b1', name: `${SECRET} board`, kind: 'kanban' }];
  if (/\/members$/.test(path)) return [{ user: grace, role: 'member' }];
  if (path === '/notifications/unread-count') return { unread: 7 };
  if (path.startsWith('/filters')) return { items: [{ id: 'f1', name: `${SECRET} filter`, oql: 'x', description: '' }], next_cursor: null };
  return { items: [], next_cursor: null };
}

/** `api.list` always gives a list. */
const listOf = (path) => { const a = answer(path); return a.items ?? a; };

let app;
beforeAll(() => {
  modelModals();
  fakeLayout();
  Element.prototype.showPopover ??= () => {};
  Element.prototype.hidePopover ??= () => {};
  // Over at once.
  Element.prototype.animate = () => ({ cancel() {}, finished: Promise.resolve(), set onfinish(f) { if (f) setTimeout(f); } });
  Element.prototype.getAnimations ??= () => [];
  Element.prototype.scrollIntoView ??= () => {};
  window.matchMedia ??= () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
});
afterEach(async () => {
  answerConfirm(false);
  if (app) await unmount(app);
  document.body.replaceChildren();
});
const shown = () => (flushSync(), document.documentElement.textContent + document.body.innerHTML);
/** What is left of Ada on the screen; the address says what Bob typed, no more. */
const left = () => shown().replaceAll('zebra-ada', '').match(/.{0,60}zebra.{0,30}/gi) ?? [];
const settle = async () => {
  for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 10));
  flushSync();
};

/** Screens, and what Ada finds there. */
const SCREENS = {
  '/': 'Zebra project',
  '/u': 'zebra-grace',
  '/u/zebra-ada': 'Zebra diary',
  '/projects': 'Zebra project',
  '/projects/ONE': 'Zebra project',
  '/issues/ONE-1': 'Zebra issue',
  '/projects/ONE/pages': 'Zebra plan',
};

it('leaves nothing of the last person to the next', async () => {
  api.get.mockImplementation(async (path) => structuredClone(answer(path)));
  api.list.mockImplementation(async (path) => structuredClone(listOf(path)));
  history.replaceState(null, '', '/');
  app = mount(App, { target: document.body });
  await vi.waitFor(() => (flushSync(), expect(session.status).toBe('authed')));
  for (const [at, what] of Object.entries(SCREENS)) {
    navigate(at);
    await vi.waitFor(() => expect(shown(), at).toContain(what), { timeout: 4000 });
  }
  ui.paletteOpen = true;
  await vi.waitFor(() => expect(shown()).toContain('Zebra filter'), { timeout: 4000 });
  ui.paletteOpen = false;
  await Promise.all([loadPeople(), loadInbox()]);
  requestMentions('ONE', ['grace']);
  await vi.waitFor(() => expect(mentionResolver('ONE')('grace')).toBeTruthy());
  expect(notifications.unread).toBe(7);
  toast.info('Zebra diary moved to trash');

  // What is asked now is answered when Ada is gone.
  const late = [];
  const hold = (from) => (path) => new Promise((r) => late.push(() => r(structuredClone(from(path)))));
  api.get.mockImplementation(hold(answer));
  api.list.mockImplementation(hold(listOf));
  people.loaded = false;
  loadPeople();
  loadInbox();
  requestMentions('ONE', ['linus']);
  await settle();
  Object.assign(pageUi, { place: { text: 'Zebra' } });
  issueUi.contextProject = 'ONE';
  const asked = confirmAction({ title: 'Zebra?' });
  await signOut();
  await vi.waitFor(() => (flushSync(), expect(location.pathname).toBe('/login')));

  // Nobody answered the question.
  expect(await asked).toBe(false);
  expect([pageUi.place, issueUi.contextProject]).toEqual([null, '']);
  expect(['ONE', 's1', 's2'].flatMap((ref) => pageTree(ref).nodes)).toEqual([]);
  api.get.mockImplementation((path) => (path === '/me' ? Promise.resolve(bob) : new Promise(() => {})));
  api.list.mockImplementation(() => new Promise(() => {}));
  await login('bob', 'x');
  for (const reply of late) reply();
  await settle();
  expect(session.user.id).toBe('u2');
  expect(document.querySelector('nav.sidebar')).not.toBeNull();
  for (const at of Object.keys(SCREENS)) {
    navigate(at);
    await settle();
    expect(left(), at).toEqual([]);
  }
  ui.paletteOpen = true;
  await settle();
  expect(left()).toEqual([]);
  expect(people.users).toEqual([]);
  expect(mentionResolver('ONE')('grace')).toBeNull();
  expect(notifications).toMatchObject({ unread: 0, items: [] });
}, 30_000);

// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The whole app: one person signs out, another signs on in the same tab, and
// nothing of the first one is left. The server is fake, the API client is not.
// (lib/forget.test.js finds shared state that nobody thought of,
// lib/api.person.test.js shows that no request answers the wrong person.)
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeAll, expect, it, vi } from 'vitest';
import { modelModals } from './components/__fixtures__/modal.js';
import { fakeLayout } from './editor/testing.js';

vi.mock('./state/live.svelte.js', () => ({ live: { subscribe: () => () => {}, resume() {} }, liveState: { status: 'live' } }));

const { default: App } = await import('./App.svelte');
const { answerConfirm, confirmAction } = await import('./state/confirm.svelte.js');
const { issueUi } = await import('./state/issueUi.svelte.js');
const { mentionResolver, requestMentions } = await import('./state/mentions.svelte.js');
const { navigate } = await import('./state/nav.svelte.js');
const { loadInbox, notifications } = await import('./state/notifications.svelte.js');
const { pageTree } = await import('./state/pageTrees.svelte.js');
const { loadPeople, people } = await import('./state/people.svelte.js');
const { pageUi } = await import('./pages/actions.svelte.js');
const { createProject, loadProjects, projects } = await import('./state/projects.svelte.js');
const { loadInstance } = await import('./state/instance.svelte.js');
const { login, savePrefs, session, verifyIdentity } = await import('./state/session.svelte.js');
const { createToken, loadTokens, tokens } = await import('./state/tokens.svelte.js');
const { sendNew, onItsWay } = await import('./state/outbox.svelte.js');
const { api } = await import('./lib/api.js');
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

/** How the server answers now: `(path, method) => body`, or a promise of one. */
let serve;

let app;
beforeAll(() => {
  vi.stubGlobal('fetch', async (url, init) => new Response(JSON.stringify((await serve(url.replace('/api/v1', ''), init.method)) ?? null), { headers: { 'content-type': 'application/json' } }));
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
  serve = answer;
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
  serve = (path, method) => path === '/auth/logout' ? null : new Promise((r) => late.push(() => r(method === 'GET' ? answer(path) : { ...pageOf('late'), ...project, token: 'odk_x', key: 'LATE' })));
  people.loaded = false;
  loadPeople();
  loadInbox();
  loadProjects({ force: true });
  loadTokens({ force: true });
  requestMentions('ONE', ['linus']);
  // The same for everyone, so it is still answered.
  const shared = vi.fn();
  loadInstance({ force: true }).then(shared);
  // Saves, too, and what they would do then.
  const acted = vi.fn();
  savePrefs({ density: 'compact' });
  createToken({ name: 'Zebra' }).then(acted);
  createProject({ key: 'LATE' }).then(acted);
  sendNew('d', 'Zebra', () => api.post('/projects/ONE/pages', {}), acted).finally(acted);
  await settle();
  // From now on, saves wait until it is known who is signed on.
  verifyIdentity();
  await settle();
  expect(late.length).toBeGreaterThan(8);
  Object.assign(pageUi, { place: { text: 'Zebra' } });
  issueUi.contextProject = 'ONE';
  const asked = confirmAction({ title: 'Zebra?' });
  await signOut();
  await vi.waitFor(() => (flushSync(), expect(location.pathname).toBe('/login')));

  // Nobody answered the question.
  expect(await asked).toBe(false);
  expect([pageUi.place, issueUi.contextProject]).toEqual([null, '']);
  expect(['ONE', 's1', 's2'].flatMap((ref) => pageTree(ref).nodes)).toEqual([]);
  // The server is slow for Bob, so whatever shows is what the tab remembers.
  const his = [];
  serve = (path, method) => (path === '/me' ? bob : path === '/auth/login' ? null : new Promise((r) => his.push({ path, method, reply: r })));
  await login('bob', 'x');
  for (const reply of late) reply();
  await settle();
  expect(acted).not.toHaveBeenCalled();
  expect(shared).toHaveBeenCalled();
  expect(onItsWay('d')).toBeNull();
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

  // Nothing of his waits for an answer that Ada will never get.
  loadPeople();
  loadTokens();
  savePrefs({ density: 'cozy' });
  await settle();
  const wanted = his.map((h) => `${h.method} ${h.path.split('?')[0]}`);
  expect(wanted).toEqual(expect.arrayContaining(['GET /projects', 'GET /spaces', 'GET /users', 'GET /me/tokens', 'PUT /me/preferences', 'GET /notifications/unread-count']));
  for (const h of his) h.reply(h.path.startsWith('/projects?') ? [{ ...project, id: 'p9', key: 'BOB', name: 'His project' }] : h.path.startsWith('/me/token-policy') ? { max_lifetime_days: null } : { items: [], next_cursor: null });
  await vi.waitFor(() => expect(projects.items.map((p) => p.key)).toEqual(['BOB']));
  await vi.waitFor(() => expect([tokens.status, people.loaded]).toEqual(['ready', true]));
}, 30_000);

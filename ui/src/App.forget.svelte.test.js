// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The whole app: one person signs out, another signs on in the same tab, and
// nothing of the first one is left. The server is fake, the API client is not.
// (lib/forget.test.js finds shared state that nobody thought of,
// lib/api.person.test.js shows that no request answers the wrong person.)
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { modelModals } from './components/__fixtures__/modal.js';
import { paste } from './components/__fixtures__/paste.js';
import { fakeLayout } from './editor/testing.js';

vi.mock('./state/live.svelte.js', () => ({ live: { subscribe: () => () => {}, resume() {} }, liveState: { status: 'live' } }));

const { default: App } = await import('./App.svelte');
const { hasDrafts } = await import('./lib/drafts.js');
const { forgetPerson } = await import('./lib/forget.js');
const { boundCommands } = await import('./state/commands.js');
const { answerConfirm, confirmAction, confirmState } = await import('./state/confirm.svelte.js');
const { issueUi, openCreateIssue } = await import('./state/issueUi.svelte.js');
const { mentionResolver, requestMentions } = await import('./state/mentions.svelte.js');
const { navigate } = await import('./state/nav.svelte.js');
const { loadInbox, notifications } = await import('./state/notifications.svelte.js');
const { pageTree } = await import('./state/pageTrees.svelte.js');
const { loadPeople, people } = await import('./state/people.svelte.js');
const { pageUi } = await import('./pages/actions.svelte.js');
const { createProject, loadProjects, projects } = await import('./state/projects.svelte.js');
const { loadInstance } = await import('./state/instance.svelte.js');
const { endSession, login, savePrefs, session, verifyIdentity } = await import('./state/session.svelte.js');
const { createToken, loadTokens, tokens } = await import('./state/tokens.svelte.js');
const { sendNew, onItsWay } = await import('./state/outbox.svelte.js');
const { api } = await import('./lib/api.js');
const { signOut } = await import('./state/signOut.js');
const { toast, toasts } = await import('./state/toasts.svelte.js');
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

const json = (status, body) => new Response(JSON.stringify(body ?? null), { status, headers: { 'content-type': 'application/json' } });
/** How the server answers now: `(path, method) => body` or a whole response, or a promise of one. */
let serve;

let app;
beforeAll(() => {
  vi.stubGlobal('fetch', async (url, init) => {
    const body = await serve(url.replace('/api/v1', ''), init.method);
    return body instanceof Response ? body : json(200, body);
  });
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
// Whatever a test left behind, also one that failed halfway: the next starts afresh.
afterEach(async () => {
  answerConfirm(false);
  if (app) await unmount(app);
  app = null;
  endSession();
  forgetPerson();
  Object.assign(session, { status: 'loading', expired: false, switchedTo: null });
  ui.paletteOpen = false;
  toasts.items = [];
  sessionStorage.clear();
  localStorage.clear();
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

/** Places where something is written, and how it is sent. */
const input = (el, text) => ((el.value = text), el.dispatchEvent(new Event('input', { bubbles: true })), flushSync());
const found = (selector) => vi.waitFor(() => (flushSync(), document.querySelector(selector) ?? Promise.reject(new Error(`no ${selector}`))), { timeout: 4000 });
async function write(within, words) {
  (await found(`${within} .editor`)).querySelector('textarea, .text[tabindex]')?.focus();
  paste(await found(`${within} .rich:not([hidden]) .ProseMirror`), words);
}
const press = (within, name) => [...document.querySelectorAll(`${within} button`)].find((b) => b.textContent.trim() === name).click();
const WRITING = {
  'a new issue': {
    at: '/projects',
    within: '.create-issue',
    method: 'POST',
    async open() {
      await vi.waitFor(() => expect(projects.status).toBe('ready'));
      openCreateIssue({ projectKey: 'ONE' });
      input(await found('.create-issue .summary input'), 'Zebra thing');
      await vi.waitFor(() => expect(shown()).toContain('Zebra type'));
    },
    send: () => document.querySelector('#create-issue').requestSubmit(),
    made: { ...issue, id: 'i9', key: 'ONE-9' },
  },
  'a comment': { at: '/issues/ONE-1', within: '.composer', method: 'POST', send: () => press('.composer', 'Comment'), made: { id: 'c1', body: 'Zebra', author: ada, created_at: '2026-01-01T00:00:00Z' } },
  'a description': {
    at: '/issues/ONE-1',
    within: 'section.desc',
    method: 'PATCH',
    open: async () => {
      await vi.waitFor(() => expect(shown()).toContain('Zebra issue'));
      await vi.waitFor(() => boundCommands().find((c) => c.id === 'issue-edit-description').run());
    },
    send: () => press('section.desc', 'Save'),
    made: { ...issue, description: 'Zebra words', updated_at: '2026-01-02T00:00:00Z' },
  },
  'a new page': {
    at: '/projects/ONE/pages?view=new',
    within: 'form.editing',
    method: 'POST',
    open: async () => input(await found('textarea.title'), 'Zebra page'),
    send: () => document.querySelector('form.editing').requestSubmit(),
    made: { ...pageOf('page'), version: 1, body: '', path: '/projects/ONE/pages/x-x2345678', project: { id: 'p1', key: 'ONE' } },
  },
};
const ENDS = { 'comes through': 200, 'is forbidden': 403, 'is refused': 422, 'meets a newer version': 409, 'fails': 500, 'gets lost': 'lost' };

/** Ada writes, sends if `end` says how that ends, writes on and leaves at once; Bob signs on, and then the answer comes. */
async function adaLeavesBobComes(what, end) {
  const { at, within, method, open, send, made } = WRITING[what];
  serve = answer;
  localStorage.clear();
  history.replaceState(null, '', at);
  app = mount(App, { target: document.body });
  await vi.waitFor(() => (flushSync(), expect(session.status).toBe('authed')));
  await open?.();
  await write(within, 'Zebra words');
  const reply = Promise.withResolvers();
  const sent = vi.fn();
  if (end && end !== 'ended') {
    serve = (path, m) => (m === method && !path.startsWith('/auth/') && !path.startsWith('/search/') ? (sent(path), reply.promise) : answer(path));
    send();
    await vi.waitFor(() => expect(sent).toHaveBeenCalledOnce());
    await write(within, ' and more Zebra words');
  }
  // The answer to a sign-out or sign-on is not the one that is held.
  const held = serve;
  serve = (path, m) => (path === '/me' ? bob : path.startsWith('/auth/') ? null : held(path, m));
  if (end === 'ended') {
    // Asks nothing, so the editor still holds the last words.
    endSession();
    navigate('/login', { force: true });
  } else {
    const leaving = signOut('/login');
    await vi.waitFor(() => expect(confirmState.request?.title).toBe('Sign out without saving?'));
    answerConfirm(true);
    await leaving;
  }
  await login('bob', 'x');
  toasts.items = [];
  if (end === 'lost') reply.reject(new TypeError('failed'));
  else if (made && end >= 200) reply.resolve(json(end, end === 200 ? made : { type: 'refused', title: 'Zebra', status: end, detail: 'Zebra', errors: {}, current: made }));
  // Longer than the editor waits before it hands over what was typed.
  await new Promise((r) => setTimeout(r, 250));
  await settle();
}

describe.each(Object.keys(WRITING))('%s of someone who signed out', (what) => {
  it.each([['is not sent', null], ['is cut off by the end of the session', 'ended'], ...Object.entries(ENDS)])('leaves the next person nothing when it %s', async (_, end) => {
    await adaLeavesBobComes(what, end);
    expect(session.user.id).toBe('u2');
    expect(toasts.items).toEqual([]);
    expect(hasDrafts()).toBe(false);
    expect(JSON.stringify({ ...sessionStorage })).not.toMatch(/words/);
    // Bob can write there himself: nothing is locked, or said to be on its way.
    const { at, open, within } = WRITING[what];
    navigate(at);
    await open?.();
    await write(within, 'His own');
    await settle();
    expect(shown()).not.toMatch(/Zebra words|still being sent/i);
    expect(document.querySelectorAll(`${within} [aria-busy="true"], ${within} button:disabled`)).toHaveLength(0);
  });
}, 20_000);

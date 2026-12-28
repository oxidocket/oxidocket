// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The whole app: the questions about unsaved text can be asked on every
// screen, and what is typed into a dialog or a form counts, too.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { modelModals } from './components/__fixtures__/modal.js';
import { paste } from './components/__fixtures__/paste.js';
import { fakeLayout } from './editor/testing.js';

vi.mock('./lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(), post: vi.fn(async () => {}), patch: vi.fn(), delete: vi.fn() } }));
vi.mock('./state/live.svelte.js', () => ({ live: { subscribe: () => () => {}, resume() {} }, liveState: { status: 'live' } }));

const { api, ApiError } = await import('./lib/api.js');
const { default: App } = await import('./App.svelte');
const { hasDrafts, loadBasedDraft, saveDraft } = await import('./lib/drafts.js');
const { answerConfirm, confirmState } = await import('./state/confirm.svelte.js');
const { openCreateIssue } = await import('./state/issueUi.svelte.js');
const { nav, navigate } = await import('./state/nav.svelte.js');
const { projects, resetProjects } = await import('./state/projects.svelte.js');
const { endSession, session } = await import('./state/session.svelte.js');
const { signOut } = await import('./state/signOut.js');
const { toasts } = await import('./state/toasts.svelte.js');

const ada = { id: 'u1', username: 'ada', display_name: 'Ada', is_admin: true, preferences: {} };
const settings = {
  instance_name: 'Acme', logo_url: null, default_theme: 'dark', banner: null, signup: null, default_project_visibility: 'private', session_ttl_hours: null, max_token_lifetime_days: null,
  maintenance: { enabled: false, message: null, expected_end_at: null },
  effective: { signup: { enabled: false, mode: 'off', allowed_domains: [], source: 'environment' }, session_ttl_hours: 336, session_ttl_source: 'environment', banner_active: false },
  version: 3,
};
const project = (key) => ({ id: key, key, name: `Project ${key}`, my_role: 'member', is_archived: false });
let me;
let mine;
let app;
beforeAll(() => {
  modelModals();
  fakeLayout();
  Element.prototype.showPopover ??= () => {};
  Element.prototype.hidePopover ??= () => {};
  Element.prototype.animate ??= () => ({ cancel() {}, finished: Promise.resolve() });
  Element.prototype.scrollIntoView ??= () => {};
  window.matchMedia ??= () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
});
beforeEach(() => {
  sessionStorage.clear();
  toasts.items = [];
  me = { ...ada };
  mine = [project('ONE'), project('TWO')];
  resetProjects();
  api.list.mockImplementation(async (path) => (path.startsWith('/projects?') ? mine : []));
  api.get.mockImplementation(async (path) => {
    if (path === '/auth/session') return { signed_in: true, me };
    if (path === '/admin/settings') return { data: settings, etag: '"3"' };
    if (/\/workflow$/.test(path)) return { statuses: [{ id: 's1', name: 'Open', category: 'todo', position: 0 }], transitions: [], restricted: false, version: 1 };
    if (/\/issue-types$/.test(path)) return [{ id: 't1', name: 'Task', icon: 'check', color: '#888888', level: 0 }];
    const key = /^\/projects\/([A-Z]+)$/.exec(path)?.[1];
    if (key) return project(key);
    if (/^\/projects\//.test(path)) return [];
    return { items: [], next_cursor: null };
  });
});
afterEach(async () => {
  answerConfirm(false);
  if (app) await unmount(app);
  app = null;
  document.body.replaceChildren();
  vi.clearAllMocks();
});
async function start(at) {
  history.replaceState(null, '', at);
  app = mount(App, { target: document.body });
  await vi.waitFor(() => (flushSync(), expect(session.status).toBe('authed')));
}
const text = () => (flushSync(), document.body.textContent.replace(/\s+/g, ' '));
const shows = (t) => vi.waitFor(() => expect(text()).toContain(t), { timeout: 4000 });
const button = (name) => [...document.querySelectorAll('button')].find((b) => (b.getAttribute('aria-label') ?? b.textContent.trim()) === name);
const type = (field, value) => ((field.value = value), field.dispatchEvent(new Event('input', { bubbles: true })), flushSync());
/** Whether the browser asks before it closes or reloads the page. */
const warns = () => !dispatchEvent(new Event('beforeunload', { cancelable: true }));

it('a new password screen asks before it signs you out', async () => {
  me.must_change_password = true;
  await start('/');
  await shows('Choose your password');
  saveDraft('ONE-1', 'comment', 'half a thought');
  button('Sign out').click();
  // It has no menu and no shell, but the question can be seen there.
  await shows('Sign out without saving?');
  expect(api.post).not.toHaveBeenCalled();
  button('Stay signed on').click();
  flushSync();
  expect(text()).not.toContain('Sign out without saving?');
  expect(session.status).toBe('authed');
});
it('a question is gone with the session it was asked in', async () => {
  await start('/projects');
  saveDraft('ONE-1', 'comment', 'half a thought');
  signOut();
  await shows('Sign out without saving?');
  endSession();
  flushSync();
  expect(confirmState.request).toBeNull();
});
it('changed settings count as unsaved', async () => {
  await start('/admin/settings');
  await vi.waitFor(() => (flushSync(), expect([...document.querySelectorAll('input')].some((i) => i.value === 'Acme')).toBe(true)), { timeout: 4000 });
  expect(warns()).toBe(false);
  type([...document.querySelectorAll('input')].find((i) => i.value === 'Acme'), 'Acme Ltd');
  expect(warns()).toBe(true);
  signOut();
  expect(confirmState.request?.title).toBe('Sign out without saving?');
});

describe('Create issue', () => {
  const summary = () => document.querySelector('.create-issue .summary input');
  const description = () => document.querySelector('.create-issue .editor[aria-label="Description"]');
  async function fill() {
    await start('/projects');
    await vi.waitFor(() => expect(projects.status).toBe('ready'));
    openCreateIssue({ projectKey: 'ONE' });
    await vi.waitFor(() => (flushSync(), expect(summary()).not.toBeNull()));
    await shows('Task');
    expect(warns()).toBe(false);
    type(summary(), 'A new thing');
    await more('all about it');
  }
  async function more(words) {
    await vi.waitFor(() => (flushSync(), expect(description()).not.toBeNull()), { timeout: 4000 });
    if (!description().querySelector('.ProseMirror')) description().querySelector('textarea, .text[tabindex]').focus();
    const surface = await vi.waitFor(() => description().querySelector('.rich:not([hidden]) .ProseMirror') ?? Promise.reject(new Error('not ready')), { timeout: 4000 });
    paste(surface, words);
  }
  const escape = () => {
    const e = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true });
    summary().dispatchEvent(e);
    return e.defaultPrevented;
  };

  it('asks before it goes: signing out, reloading, Escape and Cancel', async () => {
    await fill();
    expect(warns()).toBe(true);
    signOut();
    expect(confirmState.request?.title).toBe('Sign out without saving?');
    answerConfirm(false);
    expect(escape()).toBe(true);
    expect(confirmState.request?.title).toBe('Discard this issue?');
    answerConfirm(false);
    button('Cancel').click();
    await vi.waitFor(() => expect(confirmState.request?.title).toBe('Discard this issue?'));
    answerConfirm(true);
    await vi.waitFor(() => (flushSync(), expect(summary()).toBeNull()));
    expect(warns()).toBe(false);
  });
  it('knows of a word that only the editor has yet', async () => {
    await fill();
    type(summary(), '');
    await more(' more');
    expect(escape()).toBe(true);
  });
  it('that is refused keeps all you wrote', async () => {
    await fill();
    api.post.mockRejectedValueOnce(new ApiError(403, { title: 'Forbidden', status: 403 }));
    document.querySelector('#create-issue').requestSubmit();
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toContain("The issue wasn't created"));
    flushSync();
    expect(summary().value).toBe('A new thing');
    expect(description().textContent).toContain('all about it');
  });
  it('keeps for the new issue what was written while it was created', async () => {
    await fill();
    const answer = Promise.withResolvers();
    api.post.mockReturnValueOnce(answer.promise);
    document.querySelector('#create-issue').requestSubmit();
    await vi.waitFor(() => expect(api.post).toHaveBeenCalled());
    const sent = api.post.mock.lastCall[1].description;
    expect(sent.trim()).toBe('all about it');
    await more(' and more');
    answer.resolve({ id: 'i9', key: 'ONE-9', summary: 'A new thing', description: sent, updated_at: '2026-01-03T00:00:00Z' });
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toBe('Created ONE-9. What you wrote since then is not saved yet.'));
    expect(loadBasedDraft('ONE-9', 'description')).toMatchObject({ text: expect.stringMatching(/all about it.* and more/), base: { updatedAt: '2026-01-03T00:00:00Z', text: sent } });
  });
  it('given up while it was created leaves nothing unsaved', async () => {
    await fill();
    const answer = Promise.withResolvers();
    api.post.mockReturnValueOnce(answer.promise);
    document.querySelector('#create-issue').requestSubmit();
    await vi.waitFor(() => expect(api.post).toHaveBeenCalled());
    button('Cancel').click();
    await vi.waitFor(() => expect(confirmState.request).not.toBeNull());
    answerConfirm(true);
    await vi.waitFor(() => (flushSync(), expect(summary()).toBeNull()));
    answer.resolve({ id: 'i9', key: 'ONE-9', summary: 'A new thing', description: 'all about it', updated_at: '2026-01-03T00:00:00Z' });
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toBe('Created ONE-9'));
    expect(hasDrafts()).toBe(false);
  });
  it('says so when it has to go to another project', async () => {
    await fill();
    projects.items = [mine[1]];
    await shows('You can’t create issues in ONE any more. This one now goes to Project TWO.');
    expect(description().textContent).toContain('all about it');
  });
  it('shows what you wrote when there is no project left for it', async () => {
    await fill();
    projects.items = [];
    await shows('You can’t create this issue any more.');
    expect(text()).toContain('A new thing');
    expect(text()).toContain('all about it');
    expect(button('Create issue').disabled).toBe(true);
    expect(warns()).toBe(true);
  });
});

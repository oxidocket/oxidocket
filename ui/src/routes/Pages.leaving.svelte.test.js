// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Every way out of the editor: nobody loses text, and nobody is left guessing.
// Each case writes into the title and the text and leaves at once, before the
// editor has handed its last words over.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { modelModals } from '../components/__fixtures__/modal.js';
import { focusoutOnRemoval } from '../components/__fixtures__/focusout.js';
import { fakeLayout } from '../editor/testing.js';
import { inAnyOrder } from '../components/__fixtures__/orders.js';
import { writeText } from '../pages/__fixtures__/writing.js';

const listeners = new Set();
vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(), post: vi.fn(), patch: vi.fn(), delete: vi.fn() } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: (topics, fn) => (listeners.add(fn), () => listeners.delete(fn)) }, liveState: { status: 'live' } }));

const { api, ApiError } = await import('../lib/api.js');
const { setDraftOwner } = await import('../lib/drafts.js');
const { crumbsFor } = await import('../shell/crumbs.js');
const { confirmState, answerConfirm } = await import('../state/confirm.svelte.js');
const { instance } = await import('../state/instance.svelte.js');
const { nav, navigate, page: shellPage } = await import('../state/nav.svelte.js');
const { projectMeta } = await import('../state/projectMeta.svelte.js');
const { session } = await import('../state/session.svelte.js');
const { default: Pages } = await import('./Pages.svelte');

const grace = { id: 'g', username: 'grace', display_name: 'Grace Hopper' };
const gone = (type = 'not_found') => { throw new ApiError(404, { type, status: 404, detail: 'not found' }); };
let project;
let other;
let page;
let answer;
let component;
const props = $state({ params: {}, query: {} });
let n = 0;

beforeAll(() => {
  modelModals();
  globalThis.scrollTo = vi.fn();
});
beforeEach(() => {
  fakeLayout();
  focusoutOnRemoval();
  sessionStorage.clear();
  localStorage.clear();
  setDraftOwner('me');
  session.status = 'authed';
  session.user = { id: 'me', username: 'me', display_name: 'Me' };
  Object.assign(shellPage, { title: '', project: '', projectKey: '', missing: false });
  const base = { description: '', visibility: 'private', is_archived: false, my_role: 'member', tickets_enabled: false, pages_enabled: true };
  project = { ...base, id: 'p1', key: `L${++n}`, name: 'Handbook' };
  other = { ...base, id: 'p2', key: `M${n}`, name: 'Library' };
  page = { id: 'x', short_id: 'x2345678', slug: 'install', version: 1, title: 'Install', body: 'Old text', path: `/projects/${project.key}/pages/install-x2345678`, project: { id: 'p1', key: project.key }, ancestors: [], updated_by: grace, updated_at: '2026-01-01T00:00:00Z', deleted_at: null };
  answer = () => page;
  api.list.mockImplementation(async () => [{ ...project }]);
  api.get.mockImplementation(async (path) => {
    if (path.startsWith('/pages/')) return structuredClone(answer());
    const key = /^\/projects\/(\w+)$/.exec(path)?.[1];
    if (key) return { ...(key === other.key ? other : project) };
    return [];
  });
});
afterEach(() => {
  leave();
  instance.maintenance = null;
  session.expired = false;
  vi.clearAllMocks();
});
function leave() {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = '';
}
function open(path, params, query) {
  history.replaceState(null, '', path + '?' + new URLSearchParams(query));
  Object.assign(nav, { route: { name: 'page' }, path, params, query, corrected: false });
  Object.assign(props, { params, query });
  component = mount(Pages, { target: document.body, props });
}
const edit = () => open(page.path, { key: project.key, path: 'install-x2345678' }, { view: 'edit' });
const writeNew = () => open(`/projects/${project.key}/pages`, { key: project.key }, { view: 'new' });
const emit = (kind, data = {}) => [...listeners].forEach((f) => f({ kind, data: { page_id: 'x', actor_id: 'g', ...data } }));
const text = () => (flushSync(), document.body.textContent.replace(/\s+/g, ' '));
const shows = (t) => vi.waitFor(() => expect(text()).toContain(t), { timeout: 4000 });
const button = (name) => [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === name);
const field = () => document.querySelector('textarea.title');
async function write() {
  await vi.waitFor(() => (flushSync(), expect(field()).not.toBeNull()), { timeout: 4000 });
  field().value = 'My title';
  field().dispatchEvent(new Event('input', { bubbles: true }));
  await writeText(' my last words');
}

/** [what happens, how, what the screen says about it] */
const LOST = [
  ['you become a viewer', () => ((project.my_role = 'viewer'), emit('member.updated')), 'You can only read this page now'],
  ['the project is archived', () => ((project.is_archived = true), emit('project.updated')), 'The project is archived'],
  ['the page moves to a project you can only read', () => ((other.my_role = 'viewer'), (page = { ...page, project: { id: 'p2', key: other.key }, path: `/projects/${other.key}/pages/install-x2345678` }), emit('page.moved')), 'You can only read this page now'],
  ['the page moves where you cannot follow', () => ((answer = gone), emit('page.moved')), 'You can’t see this page any more'],
  ['the page goes to the trash', () => ((page = { ...page, deleted_at: '2026-01-02T00:00:00Z' }), emit('page.deleted')), 'The page is in the trash'],
  ['the page is deleted for good', () => ((answer = gone), emit('page.deleted')), 'deleted this page'],
  ['your access ends', () => ((answer = gone), emit('revoked')), 'You can’t see this page any more'],
  ['pages are switched off', () => ((project.pages_enabled = false), (answer = () => gone('pages_disabled')), emit('project.updated')), 'Pages are off'],
];
describe.each(LOST)('when %s', (_, happens, says) => {
  it('says so, and lets you read and copy what you wrote', async () => {
    const copied = vi.fn(async () => {});
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText: copied } });
    edit();
    await write();
    happens();
    await shows('What you wrote is kept in this tab');
    expect(text()).toContain(says);
    expect(field()).toBeNull();
    // It stands at the top, wherever one was writing.
    if (!says.includes('any more')) expect(scrollTo).toHaveBeenCalledWith({ top: 0, behavior: 'instant' });
    expect(text()).toContain('My title');
    expect(text()).toContain('my last words');
    button('Copy').click();
    await vi.waitFor(() => expect(copied).toHaveBeenCalled());
    expect(copied.mock.calls[0][0]).toMatch(/^My title\n\n(?=[^]*Old text)[^]*my last words/);
    // The tab and the breadcrumb no longer say that you are editing.
    expect(crumbsFor(nav, shellPage).at(-1).label).not.toBe('Edit');
    vi.unstubAllGlobals();
  });
});
it('opens the page again when your access is back', async () => {
  const usual = api.get.getMockImplementation();
  open(page.path, { key: project.key, path: 'install-x2345678' }, {});
  await shows('Old text');
  api.get.mockImplementation(async () => gone());
  emit('revoked');
  await shows('You can’t see this page any more');
  await vi.waitFor(() => expect(projectMeta(project.key).status).toBe('missing'));
  api.get.mockImplementation(usual);
  emit('member.added');
  await shows('Old text');
});
it('takes the letters of someone still typing for nothing else', async () => {
  const shortcut = vi.fn();
  window.addEventListener('keydown', shortcut);
  const type = (key, more) => {
    const e = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...more });
    document.body.dispatchEvent(e);
    return e.defaultPrevented;
  };
  edit();
  await write();
  page = { ...page, deleted_at: '2026-01-02T00:00:00Z' };
  emit('page.deleted');
  await shows('What you wrote is kept in this tab');
  // H would open the history, a space would press a button or scroll.
  expect([type('h'), type(' '), type('Backspace'), type('Enter')]).toEqual([true, true, true, true]);
  expect(shortcut).not.toHaveBeenCalled();
  expect(type('c', { metaKey: true })).toBe(false);
  shortcut.mockClear();
  await new Promise((done) => setTimeout(done, 1100));
  type('h');
  expect(shortcut).toHaveBeenCalledTimes(1);
  window.removeEventListener('keydown', shortcut);
});
it('still has it after a reload of a page that is gone', async () => {
  edit();
  await write();
  answer = gone;
  emit('revoked');
  await shows('What you wrote is kept in this tab');
  leave();
  edit();
  await shows('This page isn’t here');
  expect(text()).toContain('my last words');
});
it('lets go of it when you say so', async () => {
  edit();
  await write();
  project.my_role = 'viewer';
  emit('member.updated');
  await shows('What you wrote is kept in this tab');
  button('Discard').click();
  expect(confirmState.request.title).toMatch(/Discard/);
  answerConfirm(false);
  await Promise.resolve();
  expect(text()).toContain('my last words');
  button('Discard').click();
  answerConfirm(true);
  await vi.waitFor(() => expect(text()).not.toContain('my last words'));
  leave();
  edit();
  await shows('Old text');
  expect(text()).not.toContain('kept in this tab');
});
it('goes on writing when you may again', async () => {
  edit();
  await write();
  project.my_role = 'viewer';
  emit('member.updated');
  await shows('What you wrote is kept in this tab');
  project.my_role = 'member';
  emit('member.updated');
  await shows('Restored your unsaved draft.');
  expect(field().value).toBe('My title');
});
it('does the same for a page that is not created yet', async () => {
  writeNew();
  await write();
  project.my_role = 'viewer';
  emit('member.updated');
  await shows('What you wrote is kept in this tab');
  expect(text()).toContain('my last words');
  expect(crumbsFor(nav, shellPage).at(-1).label).toBe('Pages');
});

describe('the editor stays, with your text and the caret in it', () => {
  it('while a new page is created: from then on the address is that page', async () => {
    writeNew();
    await write();
    const made = Promise.withResolvers();
    api.post.mockReturnValueOnce(made.promise);
    button('Create').click();
    await vi.waitFor(() => expect(api.post).toHaveBeenCalled());
    await writeText(' and more');
    const was = field();
    const surface = document.activeElement;
    const entries = history.length;
    page = { ...page, id: 'n', short_id: 'n2345678', title: 'My title', body: api.post.mock.lastCall[1].body, path: `/projects/${project.key}/pages/my-title-n2345678` };
    made.resolve(page);
    await vi.waitFor(() => expect(location.pathname + location.search).toBe(`${page.path}?view=edit`));
    expect(history.length).toBe(entries);
    // The router hands the new address to the screen.
    Object.assign(props, { params: { ...nav.params }, query: { ...nav.query } });
    flushSync();
    await new Promise((done) => setTimeout(done, 20));
    flushSync();
    expect(field()).toBe(was);
    expect(document.activeElement).toBe(surface);
    expect(text()).toContain('and more');
    expect(crumbsFor(nav, shellPage).at(-1).label).toBe('Edit');
    // A reload finds the page, with what is not saved.
    leave();
    open(page.path, { key: project.key, path: 'my-title-n2345678' }, { view: 'edit' });
    await vi.waitFor(() => (flushSync(), expect(text()).toContain('Restored your unsaved draft.')));
    expect(text()).toContain('and more');
    // Nothing waits under "new page".
    leave();
    writeNew();
    await vi.waitFor(() => (flushSync(), expect(field()).not.toBeNull()));
    expect(field().value).toBe('');
  });
  it('but another new page starts empty', async () => {
    writeNew();
    await write();
    const made = Promise.withResolvers();
    api.post.mockReturnValueOnce(made.promise);
    button('Create').click();
    await vi.waitFor(() => expect(api.post).toHaveBeenCalled());
    await writeText(' and more');
    page = { ...page, id: 'n', short_id: 'n2345678', title: 'My title', body: 'x', path: `/projects/${project.key}/pages/my-title-n2345678` };
    made.resolve(page);
    await vi.waitFor(() => expect(location.search).toBe('?view=edit'));
    Object.assign(props, { params: { ...nav.params }, query: { ...nav.query } });
    flushSync();
    Object.assign(props, { params: { key: project.key }, query: { view: 'new' } });
    flushSync();
    await vi.waitFor(() => (flushSync(), expect(field()?.value).toBe('')));
  });
  it('while the page moves to another project you write in', async () => {
    edit();
    await write();
    const was = field();
    page = { ...page, project: { id: 'p2', key: other.key }, path: `/projects/${other.key}/pages/install-x2345678` };
    emit('page.moved');
    await vi.waitFor(() => (flushSync(), expect(shellPage.projectKey).toBe(other.key)));
    expect(field()).toBe(was);
    expect(text()).toContain('my last words');
  });
  it('while writes are paused', async () => {
    edit();
    await write();
    instance.maintenance = { enabled: true };
    flushSync();
    expect(field().value).toBe('My title');
    expect(button('Save').disabled).toBe(true);
    expect(text()).toContain('my last words');
  });
  it('when the session ends, and it can be saved after signing on again', async () => {
    edit();
    await write();
    api.patch.mockRejectedValueOnce(new ApiError(401, { type: 'unauthorized', status: 401, detail: 'session ended' }));
    button('Save').click();
    session.expired = true;
    await vi.waitFor(() => expect(api.patch).toHaveBeenCalledTimes(1));
    await vi.waitFor(() => (flushSync(), expect(button('Save').disabled).toBe(false)));
    expect(text()).toContain('my last words');
    session.expired = false;
    api.patch.mockImplementation(async (_, body) => ({ ...page, ...body, version: 2 }));
    button('Save').click();
    await vi.waitFor(() => expect(api.patch).toHaveBeenCalledTimes(2));
    expect(api.patch.mock.lastCall[1]).toMatchObject({ version: 1, title: 'My title', body: expect.stringContaining('my last words') });
  });
  it('when the project cannot be asked about for a moment', async () => {
    edit();
    await write();
    const was = field();
    const get = api.get.getMockImplementation();
    api.get.mockImplementation(async (path) => { if (path.startsWith('/projects/')) throw new ApiError(502, { status: 502 }); return get(path); });
    emit('resync');
    await new Promise((done) => setTimeout(done, 20));
    flushSync();
    expect(field()).toBe(was);
  });
});

it('asks before you leave, also about words the editor has not handed over yet', async () => {
  edit();
  await vi.waitFor(() => (flushSync(), expect(field()).not.toBeNull()));
  const idle = new Event('beforeunload', { cancelable: true });
  dispatchEvent(idle);
  expect(idle.defaultPrevented).toBe(false);
  await writeText(' my last words');
  navigate('/projects');
  expect(confirmState.request?.title).toBe('Leave without saving?');
  answerConfirm(false);
  const closing = new Event('beforeunload', { cancelable: true });
  dispatchEvent(closing);
  expect(closing.defaultPrevented).toBe(true);
});
it('says when the page on the screen may be out of date', async () => {
  open(page.path, { key: project.key, path: 'install-x2345678' }, {});
  await shows('Old text');
  answer = () => { throw new ApiError(403, { status: 403, detail: 'no' }); };
  emit('resync');
  await shows('This page may be out of date');
  answer = () => ({ ...page, version: 2, body: 'New text' });
  button('Try now').click();
  await shows('New text');
  expect(text()).not.toContain('may be out of date');
});
it('says the same about the list of pages', async () => {
  open(`/projects/${project.key}/pages`, { key: project.key }, {});
  await shows('Write your first page');
  const get = api.get.getMockImplementation();
  api.get.mockImplementation(async (path) => { if (path.endsWith('/pages')) throw new ApiError(403, { status: 403, detail: 'no' }); return get(path); });
  emit('project.updated');
  await shows('This list may be out of date');
});
it('lets you leave without a question when nothing changed', async () => {
  edit();
  await vi.waitFor(() => (flushSync(), expect(field()).not.toBeNull()));
  confirmState.request = null;
  navigate('/projects');
  expect(confirmState.request).toBeNull();
  expect(location.pathname).toBe('/projects');
});
it('keeps everything when the tab reloads or the browser closes it', async () => {
  edit();
  await write();
  dispatchEvent(new Event('pagehide'));
  // Nothing runs after this: what is stored now is what is left.
  const stored = Object.values({ ...sessionStorage }).join('\n');
  expect(stored).toContain('my last words');
  expect(stored).toContain('My title');
});

const kept = () => Object.entries({ ...sessionStorage }).filter(([k]) => k.startsWith('oxidocket.draft.')).map(([, v]) => v).join('\n');
const asks = () => {
  const closing = new Event('beforeunload', { cancelable: true });
  dispatchEvent(closing);
  return closing.defaultPrevented;
};
/** The router hands the address to the screen. */
const follow = () => {
  Object.assign(props, { params: { key: project.key, ...nav.params }, query: { ...nav.query } });
  flushSync();
};
const title = (value) => {
  field().value = value;
  field().dispatchEvent(new Event('input', { bubbles: true }));
};
const settled = () => new Promise((done) => setTimeout(done, 200));
describe.each([
  ['a new page', () => writeNew(), 'post', 'Create', 'n', 'page.created'],
  ['a page', () => edit(), 'patch', 'Save', 'x', 'page.updated'],
])('%s', (what, start, call, name, id, kind) => {
  let sent;
  let made;
  inAnyOrder(what, {
    send: async () => {
      start();
      await write();
      sent = Promise.withResolvers();
      api[call].mockReturnValueOnce(sent.promise);
      button(name).click();
      await vi.waitFor(() => expect(api[call]).toHaveBeenCalled());
      made = { ...page, id, short_id: `${id}2345678`, title: 'My title', body: api[call].mock.lastCall[1].body, version: id === 'n' ? 1 : 2, path: `/projects/${project.key}/pages/my-title-${id}2345678` };
    },
    answer: () => {
      page = made;
      sent.resolve(structuredClone(made));
    },
    event: () => ((page = made), emit(kind, { page_id: id, version: made.version, fields: ['title', 'body'], actor_id: 'me' })),
    leave,
    back: async () => {
      start();
      await vi.waitFor(() => (flushSync(), expect(text()).toContain('my last words')), { timeout: 4000 });
      await settled();
    },
    saved: () => {
      expect(kept()).toBe('');
      expect(asks()).toBe(false);
      expect(api[call]).toHaveBeenCalledTimes(1);
    },
    gone: () => expect(kept()).toBe(''),
    more: () => writeText(' and more'),
    rest: async () => {
      follow();
      await settled();
      expect(text()).toContain('and more');
      expect(kept()).toContain('and more');
      expect(asks()).toBe(true);
    },
    replace: async () => (title('Other title'), await writeText(' other words')),
    kept: async () => {
      follow();
      await settled();
      expect(field().value).toBe('Other title');
      expect(text()).toContain('other words');
      leave();
      expect(kept()).toContain('other words');
    },
  });
  it('is not called kept once it has arrived, though your rights ended meanwhile', async () => {
    start();
    await write();
    const answer = Promise.withResolvers();
    api[call].mockReturnValueOnce(answer.promise);
    button(name).click();
    await vi.waitFor(() => expect(api[call]).toHaveBeenCalled());
    project.my_role = 'viewer';
    emit('member.updated');
    await shows('What you wrote is kept in this tab');
    answer.resolve({ ...page, id, title: 'My title', version: 2 });
    await vi.waitFor(() => expect(text()).not.toContain('kept in this tab'));
  });
  if (call === 'post') {
    it('keeps what was written on it before you left', async () => {
      start();
      await write();
      const answer = Promise.withResolvers();
      api.post.mockReturnValueOnce(answer.promise);
      button(name).click();
      await vi.waitFor(() => expect(api.post).toHaveBeenCalled());
      await writeText(' and more');
      leave();
      answer.resolve({ ...page, id, short_id: 'n2345678', title: 'My title', body: api.post.mock.lastCall[1].body, version: 1 });
      await settled();
      expect(kept()).toContain('and more');
    });
    it('is not sent again by who comes back before it is there', async () => {
      start();
      await write();
      api.post.mockReturnValueOnce(new Promise(() => {}));
      button(name).click();
      await vi.waitFor(() => expect(api.post).toHaveBeenCalled());
      leave();
      start();
      await vi.waitFor(() => (flushSync(), expect(button(name)?.disabled).toBe(true)));
    });
  }
  it('says what Cancel means while it is being saved', async () => {
    start();
    await write();
    api[call].mockReturnValueOnce(new Promise(() => {}));
    button(name).click();
    await vi.waitFor(() => expect(api[call]).toHaveBeenCalled());
    button('Cancel').click();
    expect(confirmState.request).toMatchObject({ title: 'Stop editing?', body: expect.stringContaining('still being saved') });
    answerConfirm(false);
  });
});
it('is on the screen again when you ask, or come back to the tab, after your access returned', async () => {
  open(page.path, { key: project.key, path: 'install-x2345678' }, {});
  await shows('Old text');
  for (const ask of [() => button('Check again').click(), () => dispatchEvent(new Event('focus'))]) {
    answer = gone;
    emit('revoked');
    await shows('You can’t see this page any more');
    // Not yet: nothing flickers.
    ask();
    await settled();
    expect(text()).toContain('You can’t see this page any more');
    answer = () => page;
    ask();
    await shows('Old text');
  }
});
it('the pages of a project are there again when your access is', async () => {
  open(`/projects/${project.key}/pages`, { key: project.key }, {});
  await shows('Write your first page');
  const get = api.get.getMockImplementation();
  api.get.mockImplementation(async () => gone());
  emit('revoked');
  await shows('No project called');
  api.get.mockImplementation(get);
  button('Check again').click();
  await shows('Write your first page');
});
it('gives back what you wrote when the page is back', async () => {
  edit();
  await write();
  answer = gone;
  emit('revoked');
  await shows('What you wrote is kept in this tab');
  answer = () => page;
  button('Check again').click();
  await shows('Restored your unsaved draft.');
  expect(field().value).toBe('My title');
});
it('Undo of a saved page shows what it brought back', async () => {
  const { toasts } = await import('../state/toasts.svelte.js');
  edit();
  await write();
  api.patch.mockImplementation(async (_, body) => (page = { ...page, ...body, version: page.version + 1 }));
  button('Save').click();
  await vi.waitFor(() => expect(toasts.items.at(-1)?.action?.label).toBe('Undo'));
  Object.assign(props, { params: { key: project.key, path: 'install-x2345678' }, query: {} });
  await vi.waitFor(() => (flushSync(), expect(field()).toBeNull()));
  await shows('my last words');
  toasts.items.at(-1).action.run();
  await vi.waitFor(() => (flushSync(), expect(document.querySelector('h1').textContent).toContain('Install')));
  expect(text()).not.toContain('my last words');
});

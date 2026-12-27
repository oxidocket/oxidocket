// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// What people do on the smaller page screens: the trash, a page in it, the
// history, the outline and the page as it reads.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, tick, unmount } from 'svelte';
import { fakeLayout } from '../editor/testing.js';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), post: vi.fn(), patch: vi.fn(), delete: vi.fn(), list: vi.fn(async () => []) } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));
vi.mock('../state/nav.svelte.js', async (original) => ({ ...(await original()), navigate: vi.fn(), correctAddress: vi.fn(), contentReady: vi.fn() }));

const { api } = await import('../lib/api.js');
const { pageUi } = await import('./actions.svelte.js');
const { answerConfirm, confirmState } = await import('../state/confirm.svelte.js');
const { contentReady, navigate, startRouter } = await import('../state/nav.svelte.js');
const { navigate: go, correctAddress } = await vi.importActual('../state/nav.svelte.js');
startRouter();
const { OpenPage } = await import('../state/openPage.svelte.js');
const { pageTree } = await import('../state/pageTrees.svelte.js');
const { contextCommands } = await import('../state/registry.svelte.js');
const { default: Outline } = await import('./Outline.svelte');
const { default: PageHistory } = await import('./PageHistory.svelte');
const { default: PageTrash } = await import('./PageTrash.svelte');
const { default: PageView } = await import('./PageView.svelte');

const grace = { id: 'g', username: 'grace', display_name: 'Grace Hopper' };
const page = (more = {}) => ({ id: 'x', short_id: 'x2345678', slug: 'install', version: 3, title: 'Install', body: 'Text 3', path: '/projects/E/pages/install-x2345678', project: { id: 'p', key: 'E' }, ancestors: [], updated_by: grace, updated_at: '2026-01-01T00:00:00Z', deleted_at: null, ...more });
let n = 0;
let component;
let home;
let answers;
function start(screen, props = {}) {
  component = mount(screen, { target: document.body, props: { home, ...props } });
  flushSync();
}
function opened(p = page()) {
  const open = new OpenPage();
  open.adopt(p);
  return open;
}
const button = (name) => [...document.querySelectorAll('button')].find((b) => (b.getAttribute('aria-label') ?? b.textContent.trim()) === name);
const text = () => (flushSync(), document.body.textContent.replace(/\s+/g, ' '));
const shows = (t) => vi.waitFor(() => expect(text()).toContain(t));

beforeEach(() => {
  fakeLayout();
  localStorage.clear();
  const key = `S${++n}`;
  home = { base: { project: key }, ref: key, name: 'Team', store: pageTree(key), canEdit: true, mayWrite: true, archived: false, isAdmin: true, project: key };
  answers = {};
  api.get.mockImplementation(async (path) => {
    const hit = Object.keys(answers).filter((k) => path.startsWith(k)).sort((a, b) => b.length - a.length)[0];
    return hit ? (typeof answers[hit] === 'function' ? answers[hit](path) : answers[hit]) : [];
  });
});
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
  vi.clearAllMocks();
});

describe('the trash', () => {
  const gone = { id: 'x', short_id: 'x2345678', title: 'Install', pages: 3, deleted_at: '2026-01-01T00:00:00Z', deleted_by: grace };
  beforeEach(async () => {
    answers[`/projects/${home.ref}/pages/trash`] = { items: [gone], next_cursor: null };
    start(PageTrash, { projectId: 'p' });
    await shows('Grace Hopper deleted it');
  });
  it('deletes a page for good only after a yes', async () => {
    button('Delete for good: Install').click();
    expect(confirmState.request.body).toContain('the 2 pages below it');
    answerConfirm(false);
    await new Promise((r) => setTimeout(r));
    expect(api.delete).not.toHaveBeenCalled();
    expect(text()).toContain('Install');
    button('Delete for good: Install').click();
    answerConfirm(true);
    await vi.waitFor(() => expect(api.delete).toHaveBeenCalledWith('/pages/x?permanent=true'));
    await shows('The trash is empty');
  });
  it('restores a page', async () => {
    button('Restore Install').click();
    await vi.waitFor(() => expect(api.post).toHaveBeenCalledWith('/pages/x/restore'));
    await shows('The trash is empty');
  });
});

it('a page in the trash can be restored where it is read', async () => {
  const open = opened(page({ deleted_at: '2026-01-02T00:00:00Z' }));
  start(PageView, { open, who: () => 'Grace Hopper' });
  await shows('Grace Hopper moved this page to trash');
  expect(button('Edit')).toBeUndefined();
  answers['/pages/x'] = page();
  button('Restore').click();
  await vi.waitFor(() => expect(api.post).toHaveBeenCalledWith('/pages/x/restore'));
  await vi.waitFor(() => (flushSync(), expect(button('Edit')).toBeDefined()));
  expect(text()).not.toContain('moved this page to trash');
});

describe('the history', () => {
  const version = (v, more = {}) => ({ version: v, title: 'Install', author: grace, created_at: '2026-01-01T00:00:00Z', ...more });
  /** A page with that many versions; the server gives a hundred at a time. */
  function versions(count) {
    answers['/pages/x/versions/'] = (path) => version(Number(path.split('/').at(-1)), { body: `Text ${path.split('/').at(-1)}` });
    answers['/pages/x/versions?'] = (path) => {
      const q = new URL(path, 'https://x.test').searchParams;
      const top = Number(q.get('cursor') ?? count);
      const limit = Number(q.get('limit'));
      return { items: Array.from({ length: Math.min(limit, top) }, (_, i) => version(top - i)), next_cursor: top > limit ? String(top - limit) : null };
    };
  }
  const rows = () => (flushSync(), document.querySelectorAll('nav li').length);
  it('shows what a version changed against the one before it', async () => {
    versions(3);
    start(PageHistory, { open: opened(), query: { version: '2' } });
    await vi.waitFor(() => (flushSync(), expect(document.querySelector('del')).not.toBeNull()));
    expect(document.querySelector('del').textContent).toContain('1');
    expect(document.querySelector('ins').textContent).toContain('2');
  });
  it('restores the version on the screen, and can undo that', async () => {
    versions(3);
    const open = opened();
    start(PageHistory, { open, query: { version: '2' } });
    await vi.waitFor(() => (flushSync(), expect(button('Restore version 2')).toBeDefined()));
    api.post.mockResolvedValue(page({ version: 4, body: 'Text 2' }));
    button('Restore version 2').click();
    await vi.waitFor(() => expect(api.post).toHaveBeenCalledWith('/pages/x/versions/2/restore'));
    await vi.waitFor(() => expect(navigate).toHaveBeenCalledWith(open.page.path));
    expect(open.page).toMatchObject({ version: 4, body: 'Text 2' });
  });
  it('reaches the first of more than a thousand versions, and keeps them when a new one comes in', async () => {
    versions(1234);
    const open = opened(page({ version: 1234 }));
    start(PageHistory, { open, query: {} });
    await vi.waitFor(() => expect(rows()).toBe(100));
    for (let have = 100; button('Show older versions'); have += 100) {
      button('Show older versions').click();
      await vi.waitFor(() => expect(rows()).toBe(Math.min(1234, have + 100)));
      await tick();
    }
    expect([...document.querySelectorAll('nav li')].at(-1).textContent.trim()).toMatch(/Version 1$/);
    versions(1235);
    open.adopt(page({ version: 1235 }));
    await vi.waitFor(() => expect(rows()).toBe(1235));
  });
  it('steps from an old version that is not in the list yet to its neighbor', async () => {
    versions(1234);
    start(PageHistory, { open: opened(page({ version: 1234 })), query: { version: '40' } });
    await vi.waitFor(() => expect(rows()).toBe(100));
    contextCommands().find((c) => c.title === 'Older version').run();
    expect(navigate.mock.lastCall[0]).toContain('version=39');
  });
});

describe('the outline', () => {
  it('F leads to the filter, and what you type narrows the pages down', async () => {
    const node = (id, title) => ({ id, short_id: `${id}2345678`, parent_id: null, rank: id, title, slug: id, updated_at: '2026-01-01T00:00:00Z' });
    answers[`/projects/${home.ref}/pages`] = [node('a', 'Guide'), node('b', 'Notes')];
    await home.store.load();
    start(Outline);
    const filter = contextCommands().find((c) => c.title === 'Filter pages');
    expect(filter.keys).toBe('f');
    filter.run();
    const field = document.activeElement;
    expect(field.type).toBe('search');
    field.value = 'gui';
    field.dispatchEvent(new Event('input', { bubbles: true }));
    expect(text()).toContain('1 of 2 pages');
    expect([...document.querySelectorAll('.found a')].map((a) => a.textContent.trim())).toEqual(['Guide']);
  });
});

it('E opens the editor at the paragraph on the screen', async () => {
  const open = opened(page({ body: 'One\n\nTwo\n\nThree' }));
  start(PageView, { open, who: () => 'Grace' });
  await shows('Three');
  const box = Element.prototype.getBoundingClientRect;
  Element.prototype.getBoundingClientRect = function () {
    return new DOMRect(0, { One: -200, Two: 40, Three: 300 }[this.textContent] ?? 0, 100, 20);
  };
  contextCommands().find((c) => c.keys === 'e').run();
  Element.prototype.getBoundingClientRect = box;
  expect(pageUi.place).toEqual({ index: 1, of: 3, y: 40 });
  expect(navigate).toHaveBeenCalledWith(`${open.page.path}?view=edit`);
  pageUi.place = null;
});
it('names and text run in their own direction', async () => {
  start(PageView, { open: opened(page({ title: 'מדריך', body: 'שלום' })), who: () => 'Grace' });
  await shows('שלום');
  expect(document.querySelector('h1').dir).toBe('auto');
  expect(document.querySelector('.page-text').dir).toBe('auto');
});
it('code and tables that scroll sideways can be reached by keyboard, others need no stop', async () => {
  const { reachScrolling } = await import('../lib/pages/headings.js');
  start(PageView, { open: opened(page({ body: '```\nlong\n```\n\n```\nshort\n```' })), who: () => 'Grace' });
  const [long, short] = await vi.waitFor(() => (flushSync(), document.querySelectorAll('pre').length === 2 ? document.querySelectorAll('pre') : Promise.reject(new Error('no code'))));
  Object.defineProperties(long, { scrollWidth: { value: 900, configurable: true }, clientWidth: { value: 300 } });
  reachScrolling(document.querySelector('.page-text'));
  expect([long.tabIndex, short.hasAttribute('tabindex')]).toEqual([0, false]);
  Object.defineProperty(long, 'scrollWidth', { value: 300 });
  reachScrolling(document.querySelector('.page-text'));
  expect(long.hasAttribute('tabindex')).toBe(false);
});
describe('a link to a section of the page one reads', () => {
  const body = ['One', 'Two', 'Three'].map((h) => `## ${h}\n\nText`).join('\n\n');
  const shown = page();
  let went;
  let open;
  beforeEach(async () => {
    went = [];
    window.scrollTo = () => {};
    Element.prototype.scrollIntoView = function () { went.push([location.hash, this.id]); };
    go(shown.path);
    open = opened(page({ body }));
    start(PageView, { open, who: () => 'Grace' });
    await vi.waitFor(() => (flushSync(), expect(document.querySelector('#section-two')).not.toBeNull()));
  });
  /** Where the view went since the last look, and what the address was then. */
  const places = async (ms = 20) => (flushSync(), await new Promise((r) => setTimeout(r, ms)), went.splice(0));
  function follow(href) {
    const a = document.body.appendChild(Object.assign(document.createElement('a'), { href }));
    a.click();
    a.remove();
  }
  const two = [['#two', 'section-two']];

  it('leads there from the contents, which close; the address changes first', async () => {
    const link = await vi.waitFor(() => (flushSync(), document.querySelector('.drop a[href="#two"]') ?? Promise.reject(new Error('no link'))));
    // The contents open over the text, and close once you chose or turn away.
    const contents = document.querySelector('details');
    const show = () => ((contents.open = true), contents.dispatchEvent(new Event('toggle')), flushSync());
    show();
    // Safari gives the focus to what surrounds a link that is pressed.
    document.body.dispatchEvent(new FocusEvent('focusin', { bubbles: true }));
    flushSync();
    expect(contents.open).toBe(true);
    link.click();
    expect(await places()).toEqual(two);
    flushSync();
    expect(contents.open).toBe(false);
    show();
    contents.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
    flushSync();
    expect(contents.open).toBe(false);
  });
  it.each(['#two', '/p/x2345678#two', `${shown.path}#two`])('leads there each time, however it is written: %s', async (href) => {
    for (let i = 0; i < 3; i++) {
      follow(href);
      expect(await places()).toEqual(two);
      expect(document.activeElement.id).toBe('section-two');
    }
  });
  it('leads there once: not again with a new version or a corrected path', async () => {
    follow('/p/x2345678#two');
    correctAddress(shown.path);
    expect(await places()).toEqual(two);
    open.adopt(page({ body: `${body}\n\nMore`, version: 4 }));
    correctAddress('/projects/E/pages/renamed-x2345678');
    expect(await places(500)).toEqual([]);
  });
  it('after Back, which itself returns to where one was, leads there again', async () => {
    follow('#two');
    await places();
    const popped = new Promise((r) => addEventListener('popstate', r, { once: true }));
    history.back();
    await popped;
    expect(await places()).toEqual([]);
    follow('#two');
    expect(await places()).toEqual(two);
  });
  it('Back to an address with a section does not lead there, and says that the text is in place', async () => {
    follow('#two');
    await places();
    follow('#three');
    await places();
    contentReady.mockClear();
    const popped = new Promise((r) => addEventListener('popstate', r, { once: true }));
    history.back();
    await popped;
    expect(location.hash).toBe('#two');
    expect(await places(500)).toEqual([]);
    expect(contentReady).toHaveBeenCalledOnce();
  });
  it('waits for the page it is in, even if the one before has such a section', async () => {
    follow('/p/y2345678#two');
    expect(await places(100)).toEqual([]);
    open.adopt(page({ id: 'y', short_id: 'y2345678', path: '/projects/E/pages/other-y2345678', body }));
    correctAddress('/projects/E/pages/other-y2345678');
    expect(await places(100)).toEqual(two);
  });
});
it('a change above what you read does not move it', async () => {
  const body = '## One\n\nText\n\n## Two\n\nText';
  const open = opened(page({ body }));
  start(PageView, { open, who: () => 'Grace' });
  await vi.waitFor(() => (flushSync(), expect(document.querySelector('#section-two')).not.toBeNull()));
  // "Two" stands 200px down the window; 90px of text come in above it.
  vi.stubGlobal('scrollY', 600);
  vi.stubGlobal('scrollBy', vi.fn());
  let down = 200;
  const box = Element.prototype.getBoundingClientRect;
  Element.prototype.getBoundingClientRect = function () {
    return this.id === 'section-two' ? new DOMRect(0, down, 100, 20) : new DOMRect(0, -300, 100, 20);
  };
  try {
    open.adopt(page({ version: 4, body: `More\n\n${body}` }));
    queueMicrotask(() => (down = 290));
    await vi.waitFor(() => (flushSync(), expect(scrollBy).toHaveBeenCalledWith({ top: 90, behavior: 'instant' })));
  } finally {
    Element.prototype.getBoundingClientRect = box;
    vi.unstubAllGlobals();
  }
});
it('the history never shows the versions of the page before', async () => {
  const [late, other] = [Promise.withResolvers(), page({ id: 'y', short_id: 'y2345678', version: 1, title: 'Other' })];
  const version = (v, title) => ({ version: v, title, author: grace, created_at: '2026-01-01T00:00:00Z', body: '' });
  answers['/pages/x/versions?'] = () => late.promise;
  answers['/pages/x/versions/'] = () => version(3, 'Install');
  answers['/pages/y/versions?'] = { items: [version(1, 'Other')], next_cursor: null };
  answers['/pages/y/versions/'] = version(1, 'Other');
  const open = opened();
  start(PageHistory, { open, query: {} });
  open.adopt(other);
  await vi.waitFor(() => (flushSync(), expect(document.querySelectorAll('nav li')).toHaveLength(1)));
  late.resolve({ items: [version(3, 'Install'), version(2, 'Install'), version(1, 'Install')], next_cursor: null });
  await new Promise((r) => setTimeout(r, 10));
  flushSync();
  expect(document.querySelectorAll('nav li')).toHaveLength(1);
});

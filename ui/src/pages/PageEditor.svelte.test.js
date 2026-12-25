// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Writing a page: nothing typed is lost, and nobody's change is overwritten unseen.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), post: vi.fn(), patch: vi.fn(), delete: vi.fn(), list: vi.fn(async () => []) } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));
vi.mock('../state/nav.svelte.js', async (original) => ({ ...(await original()), navigate: vi.fn() }));

const { fakeLayout } = await import('../editor/testing.js');
const { api, ApiError } = await import('../lib/api.js');
const { setDraftOwner } = await import('../lib/drafts.js');
const { navigate } = await import('../state/nav.svelte.js');
const { pageTree } = await import('../state/pageTrees.svelte.js');
const { toasts } = await import('../state/toasts.svelte.js');
const { default: PageEditor } = await import('./PageEditor.svelte');

const grace = { id: 'g', username: 'grace', display_name: 'Grace Hopper' };
const page = (more = {}) => ({ id: 'x', short_id: 'x2345678', version: 1, title: 'Install', body: 'Old text', path: '/projects/E/pages/install-x2345678', updated_by: grace, ...more });
let component;
let home;
let opened;
let n = 0;

class Opened {
  page = $state.raw(null);
  constructor(p) {
    this.page = p;
  }
  adopt(p) {
    this.page = p;
  }
}
function start(props = {}) {
  component = mount(PageEditor, { target: document.body, props: { home, ...props } });
  flushSync();
}
const edit = () => start({ open: opened });
const field = () => document.querySelector('textarea.title');
function retitle(text) {
  field().value = text;
  field().dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
}
const button = (name) => [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === name);
const cmdEnter = () => field().dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', metaKey: true, bubbles: true, cancelable: true }));
const shows = (text) => vi.waitFor(() => (flushSync(), expect(document.body.textContent).toContain(text)));
const stop = () => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = '';
};

beforeEach(() => {
  fakeLayout();
  sessionStorage.clear();
  setDraftOwner('me');
  localStorage.clear();
  toasts.items = [];
  const key = `E${++n}`;
  home = { base: { project: key }, ref: key, name: 'Team', store: pageTree(key), canEdit: true, mayWrite: true, isAdmin: false, project: key };
  opened = new Opened(page());
});
afterEach(() => {
  stop();
  vi.clearAllMocks();
});

describe('saving', () => {
  it('sends only what changed, with the version it was based on, and can undo it', async () => {
    api.patch.mockImplementation(async (_, body) => page({ version: body.version + 1, title: body.title }));
    edit();
    retitle('Set up');
    cmdEnter();
    await vi.waitFor(() => expect(navigate).toHaveBeenCalled());
    expect(api.patch).toHaveBeenCalledWith('/pages/x', { version: 1, title: 'Set up' });
    const toast = toasts.items.at(-1);
    await toast.action.run();
    expect(api.patch).toHaveBeenLastCalledWith('/pages/x', { version: 2, title: 'Install' });
  });
  it('asks for a title before it creates a page', async () => {
    start();
    cmdEnter();
    await shows('Give the page a title.');
    expect(field().getAttribute('aria-invalid')).toBe('true');
    expect(document.activeElement).toBe(field());
    api.post.mockResolvedValue(page());
    retitle('Install');
    cmdEnter();
    await vi.waitFor(() => expect(api.post).toHaveBeenCalledWith(`/projects/${home.ref}/pages`, { title: 'Install', body: '', parent_id: null }));
  });
});

describe('drafts', () => {
  it('stay when the project has no room for more text', async () => {
    api.patch.mockRejectedValue(new ApiError(409, { type: 'page_text_quota_exceeded', status: 409, detail: 'the pages of this project have reached 2 GiB of text' }));
    edit();
    retitle('One more');
    cmdEnter();
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toBe("Install wasn't saved: The pages of this project have reached 2 GiB of text"));
    expect(document.body.textContent).not.toContain('changed this while');
    expect(navigate).not.toHaveBeenCalled();
    stop();
    edit();
    expect(field().value).toBe('One more');
  });
  it('come back after leaving, and can be discarded', async () => {
    edit();
    retitle('Half a tit');
    stop();
    edit();
    expect(field().value).toBe('Half a tit');
    await shows('Restored your unsaved draft.');
    button('Discard it').click();
    flushSync();
    expect(field().value).toBe('Install');
    stop();
    edit();
    expect(document.body.textContent).not.toContain('Restored');
  });
  it('are gone once saved', async () => {
    api.patch.mockImplementation(async () => page({ version: 2, title: 'Set up' }));
    edit();
    retitle('Set up');
    cmdEnter();
    await vi.waitFor(() => expect(navigate).toHaveBeenCalled());
    stop();
    edit();
    expect(document.body.textContent).not.toContain('Restored');
  });
});

describe('when someone else saves meanwhile', () => {
  it('says nothing while they changed something else', () => {
    edit();
    retitle('Mine');
    opened.adopt(page({ version: 2, body: 'Their text' }));
    flushSync();
    expect(document.body.textContent).not.toContain('changed this while');
  });
  it('shows a clash, keeps mine on top of theirs, or takes theirs', async () => {
    edit();
    retitle('Mine');
    opened.adopt(page({ version: 2, title: 'Theirs' }));
    await shows('Grace Hopper');
    button('Keep mine').click();
    flushSync();
    expect(field().value).toBe('Mine');
    api.patch.mockImplementation(async (_, body) => page({ ...body, version: 3 }));
    opened.adopt(page({ version: 3, title: 'Theirs again' }));
    await shows('Grace Hopper');
    button('View theirs').click();
    await shows('Theirs again');
    button('Use theirs and discard mine').click();
    flushSync();
    expect(field().value).toBe('Theirs again');
  });
  it('shows a clash that only the server knew about, and saves nothing', async () => {
    api.patch.mockRejectedValue(new ApiError(409, { type: 'conflict', status: 409, current: page({ version: 2, title: 'Theirs' }) }));
    edit();
    retitle('Mine');
    cmdEnter();
    await shows('Grace Hopper');
    expect(navigate).not.toHaveBeenCalled();
    expect(field().value).toBe('Mine');
  });
});

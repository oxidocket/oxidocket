// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Writing a page: nothing typed is lost, and nobody's change is overwritten unseen.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, tick, unmount } from 'svelte';
import { writeText } from './__fixtures__/writing.js';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), post: vi.fn(), patch: vi.fn(), delete: vi.fn(), list: vi.fn(async () => []) } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));
vi.mock('../state/nav.svelte.js', async (original) => ({ ...(await original()), navigate: vi.fn() }));

const { rememberMode } = await import('../editor/mode.js');
const { fakeLayout } = await import('../editor/testing.js');
const { api, ApiError } = await import('../lib/api.js');
const { setDraftOwner } = await import('../lib/drafts.js');
const { navigate } = await import('../state/nav.svelte.js');
const { answerConfirm, confirmState } = await import('../state/confirm.svelte.js');
const { pageUi } = await import('./actions.svelte.js');
const { pageTree } = await import('../state/pageTrees.svelte.js');
const { session } = await import('../state/session.svelte.js');
const { toasts } = await import('../state/toasts.svelte.js');
const { default: PageEditor } = await import('./PageEditor.svelte');

const grace = { id: 'g', username: 'grace', display_name: 'Grace Hopper' };
const page = (more = {}) => ({ id: 'x', short_id: 'x2345678', version: 1, title: 'Install', body: 'Old text', project: { id: 'e', key: 'E' }, space: null, path: '/projects/E/pages/install-x2345678', updated_by: grace, ...more });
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
    await vi.waitFor(() => expect(api.post).toHaveBeenCalledWith(`/projects/${home.ref}/pages`, { title: 'Install', body: '', parent_id: null }, expect.anything()));
  });
});

it('waits for files before it saves', async () => {
  let arrive;
  api.upload = vi.fn(() => new Promise((ok) => (arrive = () => ok({ id: '0197f0a2-9999-4abc-8def-0123456789ab' }))));
  api.get.mockResolvedValue({ max_file_bytes: 1e6 });
  api.patch.mockResolvedValue(page({ version: 2 }));
  edit();
  await writeText('x ');
  const input = document.querySelector('input[type=file]');
  Object.defineProperty(input, 'files', { value: [new File(['abc'], 'a.txt')] });
  input.dispatchEvent(new Event('change', { bubbles: true }));
  await vi.waitFor(() => expect(api.upload).toHaveBeenCalled());
  await shows('a.txt');
  cmdEnter();
  await shows('Not saved yet. Waiting for a.txt.');
  expect(api.patch).not.toHaveBeenCalled();
  arrive();
  await vi.waitFor(() => expect(api.patch).toHaveBeenCalled());
  expect(api.patch.mock.calls[0][1].body).toContain('::file[a.txt]{ref=0197f0a2-9999-4abc-8def-0123456789ab}');
});

it('asks before a file that was not uploaded is lost, and names it', async () => {
  api.upload = vi.fn(async () => Promise.reject(new Error('offline')));
  api.get.mockResolvedValue({ max_file_bytes: 1e6 });
  edit();
  const input = document.querySelector('input[type=file]');
  Object.defineProperty(input, 'files', { value: [new File(['abc'], 'a.txt')] });
  input.dispatchEvent(new Event('change', { bubbles: true }));
  await shows('Try again');
  [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Cancel').click();
  await vi.waitFor(() => expect(confirmState.request?.body).toBe('What you wrote will be gone. a.txt is not uploaded and will be gone.'));
  cmdEnter();
  await shows('Not saved yet. a.txt could not be uploaded.');
  expect(api.patch).not.toHaveBeenCalled();
});

it('goes on when the page moves to another project, where its files have other ids', async () => {
  const [a, b] = ['1', '2'].map((n) => `0197f0a2-${n.repeat(4)}-4abc-8def-0123456789ab`);
  const text = (id) => `Old text\n\n![x](/api/v1/attachments/${id}/content)`;
  opened.page = page({ body: text(a) });
  edit();
  await writeText('new words ');
  // Within the pause before the editor hands its text over.
  const surface = document.activeElement;
  opened.page = page({ version: 2, body: text(b) });
  flushSync();
  expect(document.activeElement).toBe(surface);
  expect(surface.textContent).toContain('new words');
  api.patch.mockResolvedValue(page({ version: 3 }));
  cmdEnter();
  await vi.waitFor(() => expect(api.patch).toHaveBeenCalled());
  const [, sent] = api.patch.mock.calls[0];
  expect(sent.body).toContain('new words');
  expect(sent.body).toContain(b);
  expect(sent.body).not.toContain(a);
});

/** A server that answers when told to. */
function slow(call) {
  let answer;
  call.mockImplementationOnce((_, body) => new Promise((ok, no) => (answer = { with: (p) => ok(p), refuse: no, body })));
  return { asked: () => vi.waitFor(() => answer ?? Promise.reject(new Error('not asked'))) };
}
describe('a new page whose answer got lost', () => {
  const lost = () => new ApiError(502, { status: 502 });
  const mine = () => page({ id: 'made', title: 'Notes', body: '', created_by: { id: 'me' }, created_at: new Date().toISOString() });
  let tree;
  let there;
  beforeEach(() => {
    Object.assign(session, { user: { id: 'me' } });
    [tree, there] = [[], {}];
    api.get.mockImplementation(async (path) => (path.endsWith('/pages') ? tree : there[path.split('/').pop()]));
  });
  const has = (p, updated_at = p.created_at) => (tree.push({ id: p.id, title: p.title, updated_at, rank: '1', parent_id: null }), (there[p.id] = p));
  async function fail(e) {
    start();
    retitle('Notes');
    api.post.mockRejectedValueOnce(e);
    cmdEnter();
    await vi.waitFor(() => expect(toasts.items).toHaveLength(1));
  }
  const retry = () => (toasts.items[0].action?.run ?? cmdEnter)();

  it('is found when it is there, not created twice', async () => {
    await fail(lost());
    expect(toasts.items[0].message).toContain('may or may not be there');
    has(mine());
    retry();
    await vi.waitFor(() => expect(navigate).toHaveBeenCalledWith(mine().path, expect.anything()));
    expect(api.post).toHaveBeenCalledTimes(1);
  });
  it.each([
    ['nothing is there', () => {}],
    ['one of someone else is', () => has({ ...mine(), created_by: grace })],
    ['one with another text is', () => has({ ...mine(), body: 'Other' })],
    ['an older one is', () => has({ ...mine(), created_at: '2026-01-01T00:00:00Z' }, new Date().toISOString())],
  ])('is created again when %s', async (_, arrange) => {
    await fail(lost());
    arrange();
    api.post.mockResolvedValueOnce(mine());
    retry();
    await vi.waitFor(() => expect(navigate).toHaveBeenCalledWith(mine().path, expect.anything()));
    expect(api.post).toHaveBeenCalledTimes(2);
  });
  it('is known after a reload, too', async () => {
    await fail(lost());
    stop();
    has(mine());
    start();
    cmdEnter();
    await vi.waitFor(() => expect(navigate).toHaveBeenCalledWith(mine().path, expect.anything()));
    expect(api.post).toHaveBeenCalledTimes(1);
  });
  it('a refusal is an answer: nobody looks for it', async () => {
    await fail(new ApiError(422, { status: 422, detail: 'too deep' }));
    expect(toasts.items[0].message).toContain("The page wasn't created");
    has(mine());
    api.post.mockResolvedValueOnce(mine());
    cmdEnter();
    await vi.waitFor(() => expect(api.post).toHaveBeenCalledTimes(2));
  });
});

describe('writing on while it is being saved', () => {
  it('stays, with what is newer still unsaved, and saves that next', async () => {
    edit();
    const first = slow(api.patch);
    retitle('Set up');
    await writeText('one ');
    cmdEnter();
    const saving = await first.asked();
    retitle('Set up the ');
    await writeText('two ');
    saving.with(page({ version: 2, title: 'Set up', body: saving.body.body }));
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toBe('Set up saved. What you wrote since then is not saved yet.'));
    flushSync();
    expect(navigate).not.toHaveBeenCalled();
    // An Undo would take away what the new words stand on.
    expect(toasts.items.at(-1).action).toBeUndefined();
    // The space at the end of a title is still being typed.
    expect(field().value).toBe('Set up the ');
    expect(document.body.textContent).not.toContain('changed this while');
    // It is kept, too, on top of what was saved.
    stop();
    edit();
    expect(field().value).toBe('Set up the ');
    api.patch.mockImplementation(async (_, body) => page({ ...body, version: 3 }));
    cmdEnter();
    await vi.waitFor(() => expect(navigate).toHaveBeenCalled());
    expect(api.patch.mock.lastCall[1]).toMatchObject({ version: 2, title: 'Set up the', body: expect.stringMatching(/two[^]*one|one[^]*two/) });
  });
  it('takes what others changed in the field you left alone', async () => {
    edit();
    const first = slow(api.patch);
    await writeText('one ');
    cmdEnter();
    const saving = await first.asked();
    await writeText('two ');
    saving.with(page({ version: 3, title: 'Their title', body: saving.body.body }));
    await vi.waitFor(() => (flushSync(), expect(field().value).toBe('Their title')));
    expect(navigate).not.toHaveBeenCalled();
  });
  it('creates a new page once, and goes on with that page', async () => {
    start();
    const first = slow(api.post);
    retitle('Plan');
    cmdEnter();
    (await first.asked(), retitle('Plan B'));
    (await first.asked()).with(page({ id: 'n', short_id: 'n2345678', title: 'Plan', body: '', path: '/projects/E/pages/plan-n2345678' }));
    await vi.waitFor(() => (flushSync(), expect(document.querySelector('form').getAttribute('aria-label')).toBe('Edit page')));
    expect(navigate).not.toHaveBeenCalled();
    api.patch.mockImplementation(async (_, body) => page({ id: 'n', short_id: 'n2345678', ...body, version: 2, path: '/projects/E/pages/plan-b-n2345678' }));
    cmdEnter();
    await vi.waitFor(() => expect(navigate).toHaveBeenCalledWith('/projects/E/pages/plan-b-n2345678', expect.anything()));
    expect(api.post).toHaveBeenCalledTimes(1);
    expect(api.patch).toHaveBeenCalledWith('/pages/n', { version: 1, title: 'Plan B' });
    // Nothing is left for the next new page.
    stop();
    start();
    expect(field().value).toBe('');
  });
  it('leaves without a question when the screen went away meanwhile, and forgets the draft', async () => {
    edit();
    const first = slow(api.patch);
    retitle('Set up');
    cmdEnter();
    const saving = await first.asked();
    stop();
    saving.with(page({ version: 2, title: 'Set up' }));
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toBe('Set up saved'));
    expect(navigate).not.toHaveBeenCalled();
    edit();
    expect(document.body.textContent).not.toContain('Restored');
  });
  it('keeps what was written since, when the screen went away meanwhile', async () => {
    edit();
    const first = slow(api.patch);
    retitle('Set up');
    cmdEnter();
    const saving = await first.asked();
    retitle('Set up, with more');
    stop();
    saving.with(page({ version: 2, title: 'Set up' }));
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toBe('Set up saved'));
    edit();
    expect(field().value).toBe('Set up, with more');
  });
  it('keeps the draft when it could not be saved after all', async () => {
    edit();
    const first = slow(api.patch);
    retitle('Mine');
    cmdEnter();
    const saving = await first.asked();
    stop();
    saving.refuse(new ApiError(409, { type: 'conflict', status: 409, current: page({ version: 2, title: 'Theirs' }) }));
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toMatch(/wasn't saved: someone else changed it too/));
    edit();
    expect(field().value).toBe('Mine');
  });
});
it('goes back to the page it came from, rather than showing it twice', async () => {
  api.patch.mockImplementation(async (_, body) => page({ ...body, version: 2, path: '/projects/E/pages/set-up-x2345678' }));
  edit();
  retitle('Set up');
  cmdEnter();
  await vi.waitFor(() => expect(navigate).toHaveBeenCalled());
  const { backIf } = navigate.mock.lastCall[1];
  expect(['/projects/E/pages/install-x2345678', '/p/x2345678', '/projects/E/pages/install-x2345678#two'].map(backIf)).toEqual([true, true, true]);
  // Its history is another screen, and so are other pages.
  expect(['/projects/E/pages/install-x2345678?view=history', '/projects/E/pages/notes-y2345678', '/projects/E/pages'].map(backIf)).toEqual([false, false, false]);
});
it('opens at the paragraph someone was reading, with the caret in it', async () => {
  const box = Element.prototype.getBoundingClientRect;
  vi.stubGlobal('scrollBy', vi.fn());
  Element.prototype.getBoundingClientRect = function () {
    const at = this.parentElement?.matches('.ProseMirror, .markdown') ? [...this.parentElement.children].indexOf(this) : 0;
    return new DOMRect(0, 500 + at * 100, 100, 100);
  };
  try {
    opened = new Opened(page({ body: 'One\n\nTwo\n\nThree\n\nFour' }));
    pageUi.place = { index: 2, of: 4, y: 90 };
    edit();
    await vi.waitFor(() => (flushSync(), expect(document.activeElement?.classList.contains('ProseMirror')).toBe(true)), { timeout: 4000 });
    expect(scrollBy).toHaveBeenLastCalledWith({ top: 610, behavior: 'instant' });
    const at = getSelection().anchorNode;
    expect((at.nodeType === 1 ? at : at.parentElement).textContent).toBe('Three');
    // Only once: the next page opens at its top.
    expect(pageUi.place).toBeNull();
  } finally {
    Element.prototype.getBoundingClientRect = box;
    vi.unstubAllGlobals();
  }
});
it('puts the caret below the bars when they cover where that paragraph starts', async () => {
  const box = Element.prototype.getBoundingClientRect;
  Element.prototype.getBoundingClientRect = function () {
    if (this.matches('.editor > .bar')) return new DOMRect(0, 100, 100, 40);
    const at = this.parentElement?.matches('.ProseMirror, .markdown') ? [...this.parentElement.children].indexOf(this) : 0;
    return new DOMRect(0, 60 + at * 100, 100, 100);
  };
  vi.stubGlobal('scrollBy', vi.fn());
  try {
    opened = new Opened(page({ body: 'One\n\nTwo\n\nThree' }));
    pageUi.place = { index: 0, of: 3, y: 60 };
    edit();
    await vi.waitFor(() => (flushSync(), expect(document.activeElement?.classList.contains('ProseMirror')).toBe(true)), { timeout: 4000 });
    const at = getSelection().anchorNode;
    expect((at.nodeType === 1 ? at : at.parentElement).textContent).toBe('Two');
  } finally {
    Element.prototype.getBoundingClientRect = box;
    vi.unstubAllGlobals();
  }
});
it('says how far down its bars reach while it is open', () => {
  edit();
  expect(document.documentElement.style.getPropertyValue('--covered')).toMatch(/^calc\(var\(--topbar-height\) \+ \d+px\)$/);
  stop();
  expect(document.documentElement.style.getPropertyValue('--covered')).toBe('');
});
it('takes a pasted title as one line, as something to undo', () => {
  document.execCommand = vi.fn(() => false);
  edit();
  field().select();
  const paste = Object.assign(new Event('paste', { bubbles: true, cancelable: true }), { clipboardData: { getData: () => ' Set\r\nup \n' } });
  field().dispatchEvent(paste);
  expect(paste.defaultPrevented).toBe(true);
  expect(document.execCommand).toHaveBeenCalledWith('insertText', false, 'Set up');
  expect(field().value).toBe('Set up');
  delete document.execCommand;
});
it('Cancel asks only when there is something to lose', async () => {
  edit();
  await writeText('last words ');
  button('Cancel').click();
  expect(confirmState.request?.title).toBe('Discard your changes?');
  answerConfirm(false);
  await tick();
  expect(navigate).not.toHaveBeenCalled();
  button('Cancel').click();
  answerConfirm(true);
  await vi.waitFor(() => expect(navigate).toHaveBeenCalled());
  stop();
  edit();
  expect(document.body.textContent).not.toContain('Restored');
  navigate.mockClear();
  button('Cancel').click();
  expect(navigate).toHaveBeenCalled();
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
    // It can't be undone, so it asks, like Cancel does.
    button('Discard it').click();
    answerConfirm(false);
    await tick();
    expect(field().value).toBe('Half a tit');
    button('Discard it').click();
    answerConfirm(true);
    await vi.waitFor(() => (flushSync(), expect(field().value).toBe('Install')));
    stop();
    edit();
    expect(document.body.textContent).not.toContain('Restored');
  });
  it.each(['rich', 'source'])('can be discarded with a file on its way, which is gone with it (%s)', async (mode) => {
    const signals = [];
    api.upload = vi.fn((_, __, { signal } = {}) => (signals.push(signal), new Promise(() => {})));
    api.get.mockResolvedValue({ max_file_bytes: 1e6 });
    edit();
    retitle('Half a tit');
    stop();
    rememberMode(mode);
    edit();
    const input = document.querySelector('input[type=file]');
    Object.defineProperty(input, 'files', { value: [new File(['abc'], 'late.txt')] });
    input.dispatchEvent(new Event('change', { bubbles: true }));
    await vi.waitFor(() => expect(api.upload).toHaveBeenCalled());
    await vi.waitFor(() => (flushSync(), expect(document.querySelector('.editor').textContent + (document.querySelector('.editor textarea')?.value ?? '')).toContain('late.txt')));
    button('Discard it').click();
    answerConfirm(true);
    await vi.waitFor(() => (flushSync(), expect(field().value).toBe('Install')));
    await tick();
    flushSync();
    const editor = document.querySelector('.editor');
    expect(editor.textContent).not.toContain('late.txt');
    expect(mode === 'rich' ? editor.querySelector('.ProseMirror').textContent : editor.querySelector('textarea').value).toBe('Old text');
  });
  it('cannot be undone back into their fields once they are discarded', async () => {
    edit();
    retitle('Half a tit');
    stop();
    rememberMode('source');
    edit();
    const [title, text] = [field(), document.querySelector('.editor textarea')];
    button('Discard it').click();
    answerConfirm(true);
    await vi.waitFor(() => (flushSync(), expect(field().value).toBe('Install')));
    await tick();
    expect(field()).not.toBe(title);
    // The dialog gives the focus back to the text: its button is gone.
    expect(confirmState.returnFocus()).toBe(document.querySelector('.editor textarea'));
    expect(document.querySelector('.editor textarea')).not.toBe(text);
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
    const mine = field();
    button('Use theirs and discard mine').click();
    flushSync();
    // Undo in the same field would mix them.
    expect(field() === mine).toBe(false);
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

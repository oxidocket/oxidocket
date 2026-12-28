// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Creating an issue while the server takes its time.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { modelModals } from '../components/__fixtures__/modal.js';
import { inAnyOrder, settle } from '../components/__fixtures__/orders.js';
import { paste } from '../components/__fixtures__/paste.js';
import { fakeLayout } from '../editor/testing.js';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(async () => []), post: vi.fn(), patch: vi.fn(), delete: vi.fn() } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { api, ApiError } = await import('../lib/api.js');
const { clearAllDrafts, loadBasedDraft, setDraftOwner } = await import('../lib/drafts.js');
const { answerConfirm, confirmState } = await import('../state/confirm.svelte.js');
const { nav } = await import('../state/nav.svelte.js');
const { issueUi, openCreateIssue } = await import('../state/issueUi.svelte.js');
const { projects } = await import('../state/projects.svelte.js');
const { session } = await import('../state/session.svelte.js');
const { toasts } = await import('../state/toasts.svelte.js');
const { default: CreateIssueDialog } = await import('./CreateIssueDialog.svelte');

const ada = { id: 'u1', username: 'ada', display_name: 'Ada' };
const status = { id: 's1', name: 'Open', category: 'todo', position: 0 };
const type = { id: 't1', name: 'Task', icon: 'check', color: '#888888', level: 0 };
const project = { id: 'p1', key: 'OXI', name: 'Oxi', my_role: 'member', is_archived: false };
const issue = { id: 'i7', key: 'OXI-7', summary: 'First', description: '', updated_at: '2026-01-02T00:00:00Z', status, type };
let app;

beforeAll(() => {
  modelModals();
  fakeLayout();
  Element.prototype.showPopover ??= () => {};
  Element.prototype.scrollIntoView ??= () => {};
  window.matchMedia ??= () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
});
beforeEach(() => {
  clearAllDrafts();
  setDraftOwner(ada.id);
  Object.assign(session, { status: 'authed', user: ada });
  Object.assign(projects, { status: 'ready', items: [project] });
  toasts.items = [];
  api.list.mockResolvedValue([project]);
  api.get.mockImplementation(async (path) => (/\/workflow$/.test(path) ? { statuses: [status], transitions: [], restricted: false, version: 1 } : /\/issue-types$/.test(path) ? [type] : /\/members$/.test(path) ? [] : /^\/projects\/OXI$/.test(path) ? project : []));
  app = mount(CreateIssueDialog, { target: document.body });
});
afterEach(async () => {
  localStorage.removeItem('oxidocket.editorMode');
  answerConfirm(false);
  await unmount(app);
  document.body.replaceChildren();
  vi.clearAllMocks();
});

const dialog = () => (flushSync(), document.querySelector('dialog[open]'));
const field = () => dialog().querySelector('.summary input');
const button = (name) => [...dialog().querySelectorAll('button')].find((b) => b.textContent.trim() === name);
const summary = (value) => {
  field().value = value;
  field().dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
};
async function describeIt(words) {
  const box = () => dialog().querySelector('.editor');
  if (!box().querySelector('.ProseMirror')) box().querySelector('textarea, .text[tabindex]')?.focus();
  paste(await vi.waitFor(() => box().querySelector('.rich:not([hidden]) .ProseMirror') ?? Promise.reject(new Error('not ready')), { timeout: 4000 }), words);
}
async function open(words) {
  openCreateIssue({ projectKey: 'OXI' });
  await settle();
  summary(words);
}
let sent;
async function send(words = 'First') {
  await open(words);
  sent = Promise.withResolvers();
  api.post.mockReturnValueOnce(sent.promise);
  dialog().querySelector('form').requestSubmit();
  await vi.waitFor(() => expect(api.post).toHaveBeenCalled());
  flushSync();
}
async function giveUp() {
  button('Cancel').click();
  expect(confirmState.request).toMatchObject({ title: 'Stop editing?', body: expect.stringContaining('still being saved') });
  answerConfirm(true);
  await settle();
  expect(dialog()).toBeNull();
}
const created = () => expect(toasts.items.filter((t) => t.message === 'Created OXI-7')).toHaveLength(1);

describe('a text from a page', () => {
  const load = { id: 'p2', key: 'LOAD', name: 'Load test', my_role: 'member', visibility: 'internal' };
  const enter = (at) => {
    const e = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true });
    at.dispatchEvent(e);
    flushSync();
    // As a browser does.
    if (!e.defaultPrevented) dialog().querySelector('form').requestSubmit();
  };
  async function from(place, items) {
    Object.assign(projects, { items });
    openCreateIssue({ from: place, summary: 'Layoffs', description: '> Layoffs' });
    await settle();
  }
  async function choose(name) {
    dialog().querySelector('.where button').click();
    flushSync();
    [...document.querySelectorAll('[role=option]')].find((o) => o.textContent.includes(name)).click();
    await settle();
  }
  const notice = () => dialog().querySelector('.notice')?.textContent.replace(/\s+/g, ' ').trim();
  it('goes to the project of the page without a question', async () => {
    await from({ key: 'OXI', name: 'Oxi' }, [project, load]);
    expect(notice()).toBeUndefined();
    expect(dialog().querySelector('.where button').textContent).toContain('Oxi');
    api.post.mockResolvedValueOnce(issue);
    enter(field());
    await vi.waitFor(() => expect(api.post).toHaveBeenCalledWith('/projects/OXI/issues', expect.objectContaining({ summary: 'Layoffs' })));
  });
  it.each([[[load]], [[load, project]]])('goes elsewhere only where you send it', async (items) => {
    await from({ key: null, name: 'your space' }, items);
    expect(notice()).toBe('This text is from your space. Choose the project where the issue goes.');
    enter(field());
    dialog().querySelector('form').requestSubmit();
    await settle();
    expect(api.post).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(dialog().querySelector('.where button'));
    await choose('Load test');
    expect(notice()).toBe('This text, with the title of its page, goes from your space to Load test. Everyone signed on can read it there.');
    enter(field());
    await settle();
    expect(api.post).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(button('Create in LOAD'));
    api.post.mockResolvedValueOnce(issue);
    dialog().querySelector('form').requestSubmit();
    await vi.waitFor(() => expect(api.post).toHaveBeenCalledWith('/projects/LOAD/issues', expect.anything()));
  });
  it('Enter that ends a word of an input method is left to it', async () => {
    await from({ key: null, name: 'your space' }, [load]);
    field().focus();
    const e = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true, isComposing: true });
    field().dispatchEvent(e);
    expect(e.defaultPrevented).toBe(false);
    expect(document.activeElement).toBe(field());
  });
  it('asks where when it is sent without a project', async () => {
    await from({ key: null, name: 'your space' }, [load]);
    field().focus();
    dialog().querySelector('form').requestSubmit();
    await settle();
    expect(document.activeElement).toBe(dialog().querySelector('.where button'));
  });
  it('is not refused because its own project has no tickets', async () => {
    const own = { ...project, key: 'WIKI', tickets_enabled: false };
    Object.assign(nav, { route: { name: 'page' } });
    issueUi.contextProject = 'WIKI';
    await from({ key: 'WIKI', name: 'Wiki' }, [own, load]);
    expect(notice()).toContain('This text is from Wiki.');
    nav.route = null;
    issueUi.contextProject = '';
  });
  it('says so too when you choose another project than its own', async () => {
    await from({ key: 'OXI', name: 'Oxi' }, [project, { ...load, visibility: 'private' }]);
    await choose('Load test');
    expect(notice()).toBe('This text, with the title of its page, goes from Oxi to Load test. The members of that project can read it there.');
  });
  it('asks again when the project does not take it any more', async () => {
    await from({ key: null, name: 'your space' }, [load, project]);
    await choose('Load test');
    projects.items = [project];
    await settle();
    expect(dialog().querySelector('.where button').textContent).toContain('Choose a project');
    expect(dialog().querySelector('[role=alert]').textContent).toBe('You can’t create issues in LOAD any more.');
    // Still there when the list comes again.
    projects.items = [{ ...project }];
    await settle();
    expect(dialog().querySelector('[role=alert]')).not.toBeNull();
  });
  it('goes to its own project also when the list of projects comes later', async () => {
    const { status } = projects;
    projects.status = 'loading';
    await from({ key: 'OXI', name: 'Oxi' }, []);
    Object.assign(projects, { items: [load, project], status });
    await settle();
    expect(notice()).toBeUndefined();
    expect(dialog().querySelector('.where button').textContent).toContain('Oxi');
  });
  it('undo brings none of it into the next issue, which starts at its summary', async () => {
    localStorage.setItem('oxidocket.editorMode', 'source');
    await from({ key: 'OXI', name: 'Oxi' }, [project]);
    dialog().querySelector('.another input').click();
    const text = () => dialog().querySelector('.editor textarea');
    const before = text();
    before.focus();
    // Erased before it is sent: the same as in the next one, but undo knows more.
    before.value = '';
    before.dispatchEvent(new Event('input', { bubbles: true }));
    api.post.mockResolvedValueOnce(issue);
    dialog().querySelector('form').requestSubmit();
    await vi.waitFor(() => (flushSync(), expect(field().value).toBe('')));
    await settle();
    expect(text() === before).toBe(false);
    expect(text().value).toBe('');
    expect(document.activeElement === field()).toBe(true);
  });
  it('is over with the next issue', async () => {
    await from({ key: null, name: 'your space' }, [load]);
    await choose('Load test');
    dialog().querySelector('.another input').click();
    api.post.mockResolvedValueOnce(issue);
    dialog().querySelector('form').requestSubmit();
    await vi.waitFor(() => expect(field().value).toBe(''));
    expect(notice()).toBeUndefined();
  });
});

inAnyOrder('a new issue', {
  send,
  answer: () => sent.resolve(issue),
  leave: giveUp,
  back: () => open('Second'),
  // The second is another issue: the answer to the first leaves it alone.
  saved: () => {
    created();
    expect(field().value).toBe('Second');
    expect(field().readOnly).toBe(false);
    expect(button('Create issue').disabled).toBe(false);
  },
  gone: () => {
    created();
    expect(dialog()).toBeNull();
  },
});
it('closes when the issue is there', async () => {
  await send();
  sent.resolve(issue);
  await settle();
  created();
  expect(dialog()).toBeNull();
});
it('takes no other summary for the issue that is being created', async () => {
  await send();
  expect(field().readOnly).toBe(true);
  expect(dialog().querySelector('.chips').inert).toBe(true);
  sent.reject(new ApiError(503, { type: 'unavailable', status: 503, detail: 'away' }));
  await settle();
  expect(field().readOnly).toBe(false);
  expect(field().value).toBe('First');
  expect(dialog().querySelector('.chips').inert).toBe(false);
});
it('keeps with the issue what is written on in its description', async () => {
  await send();
  await describeIt('and more');
  sent.resolve(issue);
  await settle();
  expect(loadBasedDraft('OXI-7', 'description')).toMatchObject({ text: 'and more', base: { text: '' } });
});
it('says what was wrong also when nobody writes here any more', async () => {
  await send();
  await giveUp();
  sent.reject(new ApiError(422, { type: 'validation', status: 422, errors: { summary: ['is too long'] } }));
  await settle();
  expect(toasts.items.at(-1).message).toContain("The issue wasn't created");
});
it('an answer to the first does not free the second, which is on its way too', async () => {
  await send();
  const first = sent;
  await giveUp();
  await send('Second');
  first.resolve(issue);
  await settle();
  expect(field().readOnly).toBe(true);
});
it('says nothing in the next one about what was wrong with the first', async () => {
  await send();
  await giveUp();
  await open('Second');
  sent.reject(new ApiError(422, { type: 'validation', status: 422, errors: { summary: ['is too long'] } }));
  await settle();
  expect(dialog().textContent).not.toContain('is too long');
  expect(toasts.items.at(-1).message).toContain("wasn't created");
});

it('waits for files before it creates the issue', async () => {
  const id = '0197f0a2-9999-4abc-8def-0123456789ab';
  let arrive;
  api.upload = vi.fn(() => new Promise((ok) => (arrive = () => ok({ id }))));
  api.post.mockResolvedValue(issue);
  await open('With a file');
  await describeIt('x');
  const input = dialog().querySelector('input[type=file]');
  Object.defineProperty(input, 'files', { value: [new File(['abc'], 'a.txt')] });
  input.dispatchEvent(new Event('change', { bubbles: true }));
  await vi.waitFor(() => expect(api.upload).toHaveBeenCalled());
  await vi.waitFor(() => expect(dialog().querySelector('.uploads').textContent).toContain('a.txt'));
  button('Create issue').click();
  await vi.waitFor(() => expect(dialog().textContent).toContain('Not saved yet. Waiting for a.txt.'));
  expect(api.post).not.toHaveBeenCalled();
  arrive();
  await vi.waitFor(() => expect(api.post).toHaveBeenCalled());
  expect(api.post.mock.calls[0][1].description).toContain(`{ref=${id}}`);
});

it('asks before it loses what you changed in what it was given', async () => {
  openCreateIssue({ projectKey: 'OXI', summary: 'From a page', description: '> Words\n' });
  await settle();
  summary('From a page, and mine');
  button('Cancel').click();
  await settle();
  expect(confirmState.request).not.toBeNull();
  answerConfirm(false);
  await settle();
  expect(field().value).toBe('From a page, and mine');
});
it('asks about a file on its way, though the words are those it was given', async () => {
  api.upload = vi.fn(() => new Promise(() => {}));
  openCreateIssue({ projectKey: 'OXI', summary: 'From a page', description: '> Words\n' });
  await settle();
  const input = dialog().querySelector('input[type=file]');
  Object.defineProperty(input, 'files', { value: [new File(['abc'], 'a.txt')] });
  input.dispatchEvent(new Event('change', { bubbles: true }));
  await vi.waitFor(() => expect(dialog().querySelector('.uploads')?.textContent).toContain('a.txt'));
  // The one of the dialog, not that of the file.
  [...dialog().querySelectorAll('button')].findLast((b) => b.textContent.trim() === 'Cancel').click();
  await settle();
  expect(confirmState.request).not.toBeNull();
  answerConfirm(true);
  await settle();
  expect(dialog()).toBeNull();
});
it('starts with what it was given, which nobody has to confirm to lose, and tells who asked', async () => {
  const oncreated = vi.fn();
  const given = { projectKey: 'OXI', summary: 'From a page', description: '> Words\n\nFrom [Install](/p/k7m2qx9a)\n', oncreated };
  openCreateIssue(given);
  await settle();
  expect(field().value).toBe('From a page');
  button('Cancel').click();
  await settle();
  expect(confirmState.request).toBeNull();
  expect(dialog()).toBeNull();
  openCreateIssue(given);
  await settle();
  api.post.mockResolvedValueOnce(issue);
  dialog().querySelector('form').requestSubmit();
  await settle();
  expect(api.post.mock.calls[0][1]).toMatchObject({ summary: 'From a page', description: given.description });
  expect(oncreated).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ key: 'OXI-7' }));
  // The next one starts empty.
  openCreateIssue({ projectKey: 'OXI' });
  await settle();
  expect(field().value).toBe('');
  summary('x');
  button('Cancel').click();
  await settle();
  expect(confirmState.request).not.toBeNull();
});

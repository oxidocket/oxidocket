// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Creating an issue while the server takes its time.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeAll, beforeEach, expect, it, vi } from 'vitest';
import { modelModals } from '../components/__fixtures__/modal.js';
import { inAnyOrder, settle } from '../components/__fixtures__/orders.js';
import { paste } from '../components/__fixtures__/paste.js';
import { fakeLayout } from '../editor/testing.js';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(async () => []), post: vi.fn(), patch: vi.fn(), delete: vi.fn() } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { api, ApiError } = await import('../lib/api.js');
const { clearAllDrafts, loadBasedDraft, setDraftOwner } = await import('../lib/drafts.js');
const { answerConfirm, confirmState } = await import('../state/confirm.svelte.js');
const { openCreateIssue } = await import('../state/issueUi.svelte.js');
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
  if (!box().querySelector('.ProseMirror')) box().querySelector('textarea, [tabindex]')?.focus();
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

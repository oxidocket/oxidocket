// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Every way out of writing on an issue: nobody loses text, and nobody is left
// guessing. The same as for pages (routes/Pages.leaving.svelte.test.js).
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { modelModals } from '../../components/__fixtures__/modal.js';
import { fakeLayout } from '../../editor/testing.js';

const listeners = new Set();
vi.mock('../../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(async () => []), post: vi.fn(async () => {}), patch: vi.fn(), delete: vi.fn() } }));
vi.mock('../../state/live.svelte.js', () => ({ live: { subscribe: (_, fn) => (listeners.add(fn), () => listeners.delete(fn)) }, liveState: { status: 'live' } }));

const { api, ApiError } = await import('../../lib/api.js');
const { loadBasedDraft, loadDraft, setDraftOwner } = await import('../../lib/drafts.js');
const { answerConfirm, confirmState } = await import('../../state/confirm.svelte.js');
const { instance } = await import('../../state/instance.svelte.js');
const { navigate } = await import('../../state/nav.svelte.js');
const { session } = await import('../../state/session.svelte.js');
const { toasts } = await import('../../state/toasts.svelte.js');
const { default: IssueDetail } = await import('./IssueDetail.svelte');

const ada = { id: 'u1', username: 'ada', display_name: 'Ada', avatar_url: null };
const status = { id: 's1', name: 'Open', category: 'todo', position: 0 };
const type = { id: 't1', name: 'Task', icon: 'check', color: '#888888', level: 0 };
let n = 0;
let project;
let issue;
let gone;
let app;
const props = $state({ issueKey: '', mode: 'page', onclose: undefined });
const notFound = () => new ApiError(404, { type: 'not_found', status: 404, detail: 'not found' });

beforeAll(() => {
  modelModals();
  fakeLayout();
  Element.prototype.showPopover ??= () => {};
  Element.prototype.scrollIntoView ??= () => {};
  window.matchMedia ??= () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
});
beforeEach(() => {
  sessionStorage.clear();
  Object.assign(session, { status: 'authed', user: { ...ada, is_admin: false } });
  setDraftOwner(ada.id);
  toasts.items = [];
  gone = false;
  const key = `K${++n}`;
  project = { id: key, key, name: 'Oxi', my_role: 'member', is_archived: false };
  const make = (i) => ({ id: `${key}-${i}`, key: `${key}-${i}`, project_key: key, summary: `Summary ${i}`, description: 'Text', type, status, priority: 'medium', labels: [], assignee: null, reporter: ada, parent: null, due_date: null, estimate: null, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-02T00:00:00Z' });
  const issues = [make(1), make(2)];
  issue = issues[0];
  api.get.mockImplementation(async (path) => {
    const of = /^\/issues\/([A-Z0-9]+-\d+)/.exec(path)?.[1];
    if (of && gone) throw notFound();
    if (/\/activity/.test(path)) return { items: of === issue.key ? [{ kind: 'comment', id: 'c1', at: '2026-01-01T00:00:00Z', actor: ada, body: 'Mine' }] : [], next_cursor: null };
    if (/\/(links|watchers|members|issue-types|boards)$/.test(path)) return [];
    if (/\/workflow$/.test(path)) return { statuses: [status], transitions: [], restricted: false, version: 1 };
    if (/\/issues\?/.test(path)) return { items: [], next_cursor: null };
    if (of) return structuredClone(issues.find((i) => i.key === of));
    if (path === `/projects/${key}`) {
      if (gone === 'project') throw notFound();
      return { ...project };
    }
    return [];
  });
  history.replaceState(null, '', `/issues/${issue.key}`);
  Object.assign(props, { issueKey: issue.key, mode: 'page', onclose: undefined });
  app = mount(IssueDetail, { target: document.body, props });
});
const leave = async () => {
  if (app) await unmount(app);
  app = null;
  document.body.replaceChildren();
};
afterEach(async () => {
  await leave();
  answerConfirm(false);
  instance.maintenance = null;
  vi.clearAllMocks();
});

const text = () => (flushSync(), document.body.textContent.replace(/\s+/g, ' '));
const shows = (t) => vi.waitFor(() => expect(text()).toContain(t), { timeout: 4000 });
const button = (name, root = document) => [...root.querySelectorAll('button')].find((b) => (b.getAttribute('aria-label') ?? b.textContent.trim()) === name);
const editor = (label) => document.querySelector(`.editor[aria-label="${label}"]`);
const emit = (kind, data = {}) => [...listeners].forEach((f) => f({ kind, data: { id: issue.id, issue_id: issue.id, actor_id: 'u2', ...data } }));
/** Write into an editor, as a paste: it hands the text over only after a pause. */
async function write(label, words) {
  await vi.waitFor(() => (flushSync(), expect(editor(label)).not.toBeNull()), { timeout: 4000 });
  if (!editor(label).querySelector('.ProseMirror')) editor(label).querySelector('textarea, [tabindex]')?.focus();
  const surface = await vi.waitFor(() => editor(label).querySelector('.rich:not([hidden]) .ProseMirror') ?? Promise.reject(new Error('not ready')), { timeout: 4000 });
  surface.focus();
  const data = new Event('paste', { bubbles: true, cancelable: true });
  data.clipboardData = { getData: (t) => (t === 'text/plain' ? words : ''), files: [], types: ['text/plain'] };
  surface.dispatchEvent(data);
  return surface;
}
async function writeAll() {
  await vi.waitFor(() => (flushSync(), expect(button('Edit description')).toBeTruthy()), { timeout: 4000 });
  await write('Add a comment', 'my comment');
  button('Edit description').click();
  await write('Description', ' my last words');
}
/** Going from one issue to another that was seen before leaves the editors in place. */
async function bothSeen() {
  props.issueKey = issue.key.replace(/1$/, '2');
  await shows('Summary 2');
  props.issueKey = issue.key;
  await shows('Summary 1');
}
const press = (label, name) => button(name, editor(label)).click();
/** A server that answers when told to. */
function slow(call) {
  const answer = Promise.withResolvers();
  call.mockReturnValueOnce(answer.promise);
  return answer;
}

describe.each([
  ['the issue is deleted', () => ((gone = true), emit('issue.deleted')), 'was deleted|deleted K'],
  ['your access ends', () => ((gone = 'project'), emit('revoked')), 'You no longer have access'],
  ['you become a viewer', () => ((project.my_role = 'viewer'), emit('member.updated')), 'You can only view this issue now'],
  ['the project is archived', () => ((project.is_archived = true), emit('project.updated')), 'The project is archived'],
])('when %s', (_, happens, says) => {
  it('says so, and lets you read and copy all you wrote', async () => {
    const copied = vi.fn(async () => {});
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText: copied } });
    await writeAll();
    happens();
    await shows('Your description is kept in this tab');
    await shows('Your comment is kept in this tab');
    expect(text()).toMatch(new RegExp(says));
    expect(text()).toContain('my last words');
    expect(text()).toContain('my comment');
    expect(document.querySelector('.editor')).toBeNull();
    [...document.querySelectorAll('button')].filter((b) => b.textContent.trim() === 'Copy').forEach((b) => b.click());
    await vi.waitFor(() => expect(copied.mock.calls.flat().join('|')).toMatch(/my last words[^]*\|my comment/));
    vi.unstubAllGlobals();
    // There is nothing left to do here, so nothing to ask.
    navigate('/projects');
    expect(confirmState.request).toBeNull();
  });
});
it('keeps the letters of someone still typing from being shortcuts', async () => {
  const type = () => {
    const e = new KeyboardEvent('keydown', { key: 'c', bubbles: true, cancelable: true });
    document.body.dispatchEvent(e);
    return e.defaultPrevented;
  };
  await new Promise((done) => setTimeout(done, 1100));
  await writeAll();
  expect(type()).toBe(false);
  project.my_role = 'viewer';
  emit('member.updated');
  await shows('Your description is kept in this tab');
  expect(type()).toBe(true);
});
it('an edited comment is kept as well', async () => {
  await vi.waitFor(() => (flushSync(), expect(button('Edit comment')).toBeTruthy()), { timeout: 4000 });
  button('Edit comment').click();
  await write('Edit comment', ' my correction');
  project.my_role = 'viewer';
  emit('member.updated');
  await shows('Your change to a comment is kept in this tab');
  expect(text()).toContain('my correction');
});

describe('writing on while it is being saved', () => {
  it('a description stays open with what is newer, and saves that next', async () => {
    await writeAll();
    const first = slow(api.patch);
    press('Description', 'Save');
    const sent = api.patch.mock.lastCall[1].description;
    await write('Description', ' and more');
    first.resolve({ ...issue, description: sent, updated_at: '2026-01-03T00:00:00Z' });
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toContain('What you wrote since then is not saved yet.'));
    flushSync();
    expect(editor('Description').textContent).toContain('and more');
    expect(loadBasedDraft(issue.key, 'description')).toMatchObject({ text: expect.stringContaining('and more'), base: { updatedAt: '2026-01-03T00:00:00Z', text: sent } });
    api.patch.mockImplementationOnce(async (_, body) => ({ ...issue, ...body, updated_at: '2026-01-04T00:00:00Z' }));
    press('Description', 'Save');
    expect(api.patch.mock.lastCall[1]).toMatchObject({ description: expect.stringContaining('and more'), expected_updated_at: '2026-01-03T00:00:00Z' });
    await vi.waitFor(() => (flushSync(), expect(editor('Description')).toBeNull()));
    expect(loadBasedDraft(issue.key, 'description')).toBeNull();
  });
  it('a saved description leaves the next issue alone', async () => {
    await bothSeen();
    await writeAll();
    const first = slow(api.patch);
    press('Description', 'Save');
    const next = issue.key.replace(/1$/, '2');
    props.issueKey = next;
    await shows('Summary 2');
    await vi.waitFor(() => (flushSync(), expect(button('Edit description')).toBeTruthy()));
    button('Edit description').click();
    await write('Description', ' for the second');
    first.resolve({ ...issue, description: 'x', updated_at: '2026-01-03T00:00:00Z' });
    await vi.waitFor(() => expect(loadBasedDraft(issue.key, 'description')).toBeNull());
    flushSync();
    expect(editor('Description').textContent).toContain('for the second');
  });
  it('what follows a posted comment stays in the box, and only that', async () => {
    const surface = await write('Add a comment', 'my comment');
    const first = slow(api.post);
    press('Add a comment', 'Comment');
    await write('Add a comment', ' and the next');
    first.resolve({ id: 'c9', created_at: '2026-01-03T00:00:00Z', author: ada, body: 'my comment' });
    await vi.waitFor(() => (flushSync(), expect(document.getElementById('comment-c9')).not.toBeNull()));
    await vi.waitFor(() => expect(surface.textContent.trim()).toBe('and the next'));
    expect(loadDraft(issue.key, 'comment').trim()).toBe('and the next');
    // The caret is behind it: the next letter goes there.
    expect(document.activeElement).toBe(surface);
    expect(getSelection().anchorOffset).toBe('and the next'.length);
  });
  it('a posted comment takes nothing from the next issue', async () => {
    await bothSeen();
    await write('Add a comment', 'my comment');
    const first = slow(api.post);
    press('Add a comment', 'Comment');
    const next = issue.key.replace(/1$/, '2');
    props.issueKey = next;
    await shows('Summary 2');
    await write('Add a comment', 'for the second');
    expect(loadDraft(issue.key, 'comment')).toBe('my comment');
    first.resolve({ id: 'c9', created_at: '2026-01-03T00:00:00Z', author: ada, body: 'my comment' });
    await vi.waitFor(() => expect(loadDraft(issue.key, 'comment')).toBeNull());
    flushSync();
    expect(document.getElementById('comment-c9')).toBeNull();
    expect(editor('Add a comment').textContent).toContain('for the second');
    await leave();
    expect(loadDraft(next, 'comment')).toBe('for the second');
  });
});

describe('leaving', () => {
  it.each([['Description', 'description'], ['Add a comment', 'comment']])('asks first, down to the last word (%s)', async (label, what) => {
    await vi.waitFor(() => (flushSync(), expect(button('Edit description')).toBeTruthy()), { timeout: 4000 });
    if (label === 'Description') button('Edit description').click();
    await write(label, ' my last words');
    navigate('/projects');
    expect(confirmState.request).toMatchObject({ title: 'Leave without saving?', body: expect.stringContaining(what) });
    expect(location.pathname).toBe(`/issues/${issue.key}`);
    answerConfirm(true);
    await vi.waitFor(() => expect(location.pathname).toBe('/projects'));
    await leave();
    expect(loadDraft(issue.key, what)).toContain('my last words');
  });
  it('asks about an edited comment too', async () => {
    await vi.waitFor(() => (flushSync(), expect(button('Edit comment')).toBeTruthy()), { timeout: 4000 });
    button('Edit comment').click();
    flushSync();
    navigate(`/projects/${project.key}?issue=${issue.key}x`);
    expect(confirmState.request).toBeNull();
    await write('Edit comment', ' my correction');
    navigate('/projects');
    expect(confirmState.request?.title).toBe('Leave without saving?');
  });
  it('does not ask when the same issue stays, or about text from an earlier visit', async () => {
    await writeAll();
    navigate(`/issues/${issue.key}#comment-1`);
    navigate(`/projects/${project.key}?issue=${issue.key}`);
    expect(confirmState.request).toBeNull();
    await leave();
    app = mount(IssueDetail, { target: document.body, props });
    await shows('my comment');
    navigate('/projects');
    expect(confirmState.request).toBeNull();
    expect(location.pathname).toBe('/projects');
  });
  it('does not ask about a comment that is on its way', async () => {
    await write('Add a comment', 'my comment');
    const first = slow(api.post);
    press('Add a comment', 'Comment');
    navigate('/projects');
    expect(confirmState.request).toBeNull();
    await leave();
    first.reject(new Error('offline'));
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toContain("wasn't posted"));
    expect(loadDraft(issue.key, 'comment')).toContain('my comment');
  });
  it('offers to go on with a description when you are back', async () => {
    await writeAll();
    await leave();
    app = mount(IssueDetail, { target: document.body, props });
    await shows('You have unsaved changes to the description.');
    button('Continue editing').click();
    await vi.waitFor(() => (flushSync(), expect(editor('Description')?.textContent).toContain('my last words')));
    expect(text()).not.toContain('You have unsaved changes to the description.');
  });
});
it('says nothing about unsaved text where there is none', async () => {
  await vi.waitFor(() => (flushSync(), expect(button('Edit description')).toBeTruthy()), { timeout: 4000 });
  await new Promise((done) => setTimeout(done, 20));
  expect(text()).not.toContain('unsaved');
  project.my_role = 'viewer';
  emit('member.updated');
  await vi.waitFor(() => (flushSync(), expect(editor('Add a comment')).toBeNull()));
  await new Promise((done) => setTimeout(done, 20));
  expect(text()).not.toContain('kept in this tab');
});
it('keeps the editor open while writes are paused', async () => {
  await writeAll();
  instance.maintenance = { enabled: true };
  expect(text()).toContain('my last words');
  expect(editor('Description')).not.toBeNull();
});
it('deleting it yourself takes along what you wrote, and says so', async () => {
  project.my_role = 'admin';
  emit('member.updated');
  await writeAll();
  await vi.waitFor(() => (flushSync(), expect(button(`More actions for ${issue.key}`)).toBeTruthy()));
  props.onclose = vi.fn(() => navigate('/projects'));
  props.mode = 'panel';
  flushSync();
  button(`More actions for ${issue.key}`).click();
  flushSync();
  [...document.querySelectorAll('[role=menuitem]')].find((m) => m.textContent.includes('Delete issue')).click();
  await shows('What you wrote here and did not save goes too.');
  api.delete.mockResolvedValueOnce();
  [...document.querySelectorAll('dialog button')].find((b) => b.textContent.trim() === 'Delete issue').click();
  await vi.waitFor(() => expect(props.onclose).toHaveBeenCalled());
  expect(confirmState.request).toBeNull();
  await leave();
  expect(loadDraft(issue.key, 'comment')).toBeNull();
  expect(loadBasedDraft(issue.key, 'description')).toBeNull();
});

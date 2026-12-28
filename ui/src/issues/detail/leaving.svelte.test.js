// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Every way out of writing on an issue: nobody loses text, and nobody is left
// guessing. The same as for pages (routes/Pages.leaving.svelte.test.js).
import { flushSync, mount, tick, unmount } from 'svelte';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { modelModals } from '../../components/__fixtures__/modal.js';
import { focusoutOnRemoval } from '../../components/__fixtures__/focusout.js';
import { inAnyOrder, settle } from '../../components/__fixtures__/orders.js';
import { paste } from '../../components/__fixtures__/paste.js';
import { fakeLayout } from '../../editor/testing.js';

const listeners = new Set();
vi.mock('../../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(async () => []), post: vi.fn(async () => {}), patch: vi.fn(), delete: vi.fn() } }));
vi.mock('../../state/live.svelte.js', () => ({ live: { subscribe: (_, fn) => (listeners.add(fn), () => listeners.delete(fn)) }, liveState: { status: 'live' } }));

const { api, ApiError } = await import('../../lib/api.js');
const { loadBasedDraft, loadDraft, saveDraft, setDraftOwner } = await import('../../lib/drafts.js');
const { answerConfirm, confirmState } = await import('../../state/confirm.svelte.js');
const { instance } = await import('../../state/instance.svelte.js');
const { session } = await import('../../state/session.svelte.js');
const { toasts } = await import('../../state/toasts.svelte.js');
const { default: IssueDetail } = await import('./IssueDetail.svelte');
const { default: Board } = await import('../../routes/Board.svelte');
const { default: Project } = await import('../../routes/Project.svelte');
const { nav, navigate } = await import('../../state/nav.svelte.js');
const { projectMeta } = await import('../../state/projectMeta.svelte.js');
const { projects } = await import('../../state/projects.svelte.js');

const ada = { id: 'u1', username: 'ada', display_name: 'Ada', avatar_url: null };
const status = { id: 's1', name: 'Open', category: 'todo', position: 0 };
const type = { id: 't1', name: 'Task', icon: 'check', color: '#888888', level: 0 };
let n = 0;
let project;
let issue;
let gone;
let comments;
let app;
const props = $state({ issueKey: '', mode: 'page', onclose: undefined });
const notFound = () => new ApiError(404, { type: 'not_found', status: 404, detail: 'not found' });

beforeAll(() => {
  modelModals();
  fakeLayout();
  focusoutOnRemoval();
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
  comments = [{ kind: 'comment', id: 'c1', at: '2026-01-01T00:00:00Z', actor: ada, body: 'Mine' }, { kind: 'comment', id: 'c2', at: '2026-01-01T00:01:00Z', actor: ada, body: 'Another' }];
  api.get.mockImplementation(async (path) => {
    const of = /^\/issues\/([A-Z0-9]+-\d+)/.exec(path)?.[1];
    if (of && gone) throw notFound();
    if (of && project.tickets_enabled === false) throw new ApiError(404, { type: 'tickets_disabled', status: 404 });
    if (path.startsWith('/boards/')) throw new Error('not needed here');
    if (path === `/projects/${key}/boards`) return [{ id: 'b1', name: 'Team', kind: 'kanban', sprint_manager_role: 'member' }];
    if (/\/activity/.test(path)) return { items: of === issue.key ? comments : [], next_cursor: null };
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
  localStorage.removeItem('oxidocket.editorMode');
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
  if (!editor(label).querySelector('.ProseMirror')) editor(label).querySelector('textarea, .text[tabindex]')?.focus();
  const surface = await vi.waitFor(() => editor(label).querySelector('.rich:not([hidden]) .ProseMirror') ?? Promise.reject(new Error('not ready')), { timeout: 4000 });
  paste(surface, words);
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
/** Open a comment for editing and add to it. */
async function edit(words, id = 'c1') {
  const pencil = () => button('Edit comment', document.getElementById(`comment-${id}`) ?? document.createElement('i'));
  await vi.waitFor(() => (flushSync(), expect(pencil()).toBeTruthy()), { timeout: 4000 });
  pencil().click();
  flushSync();
  return write('Edit comment', words);
}
const second = () => issue.key.replace(/1$/, '2');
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

it.each([['the same text', '', ''], ['another draft', 'Mine too', 'Mine too']])('undo brings nothing of one issue into another (%s)', async (_, draft, shown) => {
  localStorage.setItem('oxidocket.editorMode', 'source');
  saveDraft(second(), 'comment', draft);
  await bothSeen();
  const area = () => editor('Add a comment').querySelector('textarea');
  const before = area();
  before.focus();
  props.issueKey = second();
  await shows('Summary 2');
  await vi.waitFor(() => (flushSync(), expect(area() === before).toBe(false)));
  expect(area().value).toBe(shown);
});
describe('writing on while it is being saved', () => {
  it.each(['Save', 'Cancel'])('after "%s", the focus is on the button that opened the description, unless you went on', async (how) => {
    for (const goesOn of [false, true]) {
      const edit = () => button('Edit description');
      await vi.waitFor(() => (flushSync(), expect(edit()).toBeTruthy()), { timeout: 4000 });
      edit().click();
      flushSync();
      const surface = await write('Description', how === 'Save' ? ' more' : '');
      surface.focus();
      button(how, editor('Description')).click();
      const elsewhere = document.querySelector('.summary-btn');
      if (goesOn) elsewhere.focus();
      await vi.waitFor(() => (flushSync(), expect(editor('Description')).toBeNull()), { timeout: 4000 });
      await tick();
      expect(document.activeElement).toBe(goesOn ? elsewhere : edit());
    }
  });
  it('and after a comment was edited, on the button of that comment', async () => {
    const surface = await edit('');
    surface.focus();
    press('Edit comment', 'Cancel');
    await vi.waitFor(() => (flushSync(), expect(editor('Edit comment')).toBeNull()), { timeout: 4000 });
    await tick();
    expect(document.activeElement).toBe(button('Edit comment', document.getElementById('comment-c1')));
  });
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

describe('a comment without an answer', () => {
  const said = () => toasts.items.map((t) => t.text ?? t.message).join();
  const lost = (e = new ApiError(0, { detail: 'Could not reach the server.' })) => api.post.mockRejectedValueOnce(e);
  const send = async (text) => {
    if (text) await write('Add a comment', text);
    press('Add a comment', 'Comment');
    await settle();
  };
  const arrived = (more = {}) => comments.push({ kind: 'comment', id: 'c9', at: new Date().toISOString(), actor: ada, body: 'my comment', ...more });
  beforeEach(async () => {
    api.post.mockClear();
    await bothSeen();
  });

  it('leaves the caret where someone writes on meanwhile', async () => {
    localStorage.setItem('oxidocket.editorMode', 'source');
    await leave();
    app = mount(IssueDetail, { target: document.body, props });
    await vi.waitFor(() => (flushSync(), expect(editor('Add a comment')).not.toBeNull()), { timeout: 4000 });
    const area = () => editor('Add a comment').querySelector('textarea');
    const type = (words) => {
      area().focus();
      area().setRangeText(words, area().selectionStart, area().selectionEnd, 'end');
      area().dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText' }));
      flushSync();
    };
    type('secret');
    const answer = slow(api.post);
    await send();
    type(' more');
    area().setSelectionRange(9, 9);
    answer.resolve({ id: 'c9', created_at: new Date().toISOString(), author: ada, body: 'secret' });
    await vi.waitFor(() => (flushSync(), expect(area().value.trim()).toBe('more')));
    await settle();
    expect(document.activeElement === area()).toBe(true);
    expect(area().value.slice(0, area().selectionStart).trim()).toBe('mo');
    });
  it('is given a time limit, and nobody claims to know', async () => {
    lost();
    await send('my comment');
    expect(api.post.mock.lastCall[2].signal).toBeInstanceOf(AbortSignal);
    await vi.waitFor(() => expect(said()).toContain('may or may not be posted'));
    expect(loadDraft(issue.key, 'comment')).toBe('my comment');
  });
  it('is not sent again when it had arrived, also after a reload', async () => {
    lost();
    await send('my comment');
    await vi.waitFor(() => expect(said()).toContain('may or may not'));
    await leave();
    app = mount(IssueDetail, { target: document.body, props });
    await vi.waitFor(() => (flushSync(), expect(editor('Add a comment')?.textContent).toContain('my comment')));
    arrived();
    await send();
    await vi.waitFor(() => expect(loadDraft(issue.key, 'comment')).toBeNull());
    expect(commented()).toHaveLength(1);
  });
  const inBox = () => (flushSync(), editor('Add a comment')?.textContent ?? '');
  it.each([
    ['fails', (answer) => answer.reject(new ApiError(0, {}))],
    ['comes', (answer) => answer.resolve({ id: 'c9', created_at: new Date().toISOString(), author: ada, body: 'my comment' })],
  ])('is posted as soon as the list has it, also when the answer %s later', async (_, late) => {
    const answer = slow(api.post);
    await send('my comment');
    arrived();
    emit('comment.created');
    await vi.waitFor(() => expect(loadDraft(issue.key, 'comment')).toBeNull());
    await vi.waitFor(() => expect(inBox()).not.toContain('my comment'));
    // The next one is sent meanwhile, and waits by itself.
    const next = slow(api.post);
    await send('another one');
    late(answer);
    await settle();
    expect(said()).not.toMatch(/may or may not|wasn't posted/);
    next.reject(new ApiError(0, {}));
    await vi.waitFor(() => expect(said()).toContain('may or may not'));
    expect(commented()).toHaveLength(2);
    // The late answer did not end the wait for the next one.
    arrived({ id: 'c10', body: 'another one' });
    emit('comment.created');
    await vi.waitFor(() => expect(said()).toContain('was posted'));
    expect(inBox()).not.toContain('another one');
  });
  it('leaves the box when the list has it after all', async () => {
    lost();
    await send('my comment');
    await vi.waitFor(() => expect(said()).toContain('may or may not'));
    arrived();
    emit('comment.created');
    await vi.waitFor(() => expect(said()).toContain('was posted'));
    expect(inBox()).not.toContain('my comment');
    expect(loadDraft(issue.key, 'comment')).toBeNull();
    expect(document.querySelectorAll('#comment-c9')).toHaveLength(1);
  });
  it.each([
    ['nothing arrived', null],
    ['the same words are older', { at: '2026-01-03T00:00:00Z' }],
    ['the same words are from someone else', { actor: { ...ada, id: 'u2' } }],
  ])('is sent again when %s', async (_, other) => {
    lost();
    await send('my comment');
    await vi.waitFor(() => expect(said()).toContain('may or may not'));
    if (other) arrived(other);
    api.post.mockResolvedValueOnce({ id: 'c10', created_at: new Date().toISOString(), author: ada, body: 'my comment' });
    await send();
    await vi.waitFor(() => expect(loadDraft(issue.key, 'comment')).toBeNull());
    expect(commented()).toHaveLength(2);
  });
  it('is not sent again when we cannot look', async () => {
    lost();
    await send('my comment');
    await vi.waitFor(() => expect(said()).toContain('may or may not'));
    api.get.mockRejectedValueOnce(new ApiError(500, {}));
    await send();
    await settle();
    expect(commented()).toHaveLength(1);
    expect(loadDraft(issue.key, 'comment')).toBe('my comment');
  });
  it('that was refused is just not posted, and sent again without a look', async () => {
    lost(new ApiError(422, { detail: 'too long' }));
    await send('my comment');
    await vi.waitFor(() => expect(said()).toContain("wasn't posted"));
    arrived();
    api.post.mockResolvedValueOnce({ id: 'c10', created_at: new Date().toISOString(), author: ada, body: 'my comment' });
    await send();
    await vi.waitFor(() => expect(commented()).toHaveLength(2));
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
    first.reject(new ApiError(0, {}));
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toContain('may or may not be posted'));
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

describe('an edited comment', () => {
  const field = 'comment-c1';
  it('stays open, with its draft, until the server has it', async () => {
    await edit(' my correction');
    const answer = slow(api.patch);
    press('Edit comment', 'Save');
    flushSync();
    expect(api.patch.mock.lastCall).toEqual([`/issues/${issue.key}/comments/c1`, { body: 'Mine my correction' }]);
    expect(editor('Edit comment')).not.toBeNull();
    expect(loadDraft(issue.key, field)).toBe('Mine my correction');
    expect(button('Save', editor('Edit comment')).disabled).toBe(true);
    // Once is enough.
    editor('Edit comment').querySelector('.ProseMirror').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', ctrlKey: true, metaKey: true, bubbles: true, cancelable: true }));
    expect(api.patch).toHaveBeenCalledTimes(1);
    navigate('/projects');
    expect(confirmState.request?.title).toBe('Leave without saving?');
    answerConfirm(false);
    answer.resolve({ id: 'c1' });
    await vi.waitFor(() => (flushSync(), expect(editor('Edit comment')).toBeNull()));
    expect(document.getElementById(field).textContent).toContain('Mine my correction');
    expect(document.getElementById(field).textContent).toContain('edited');
    expect(loadDraft(issue.key, field)).toBeNull();
  });
  it('that is refused stays as it is', async () => {
    await edit(' my correction');
    const answer = slow(api.patch);
    press('Edit comment', 'Save');
    await write('Edit comment', ' and more');
    answer.reject(new Error('offline'));
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toContain("Your edit wasn't saved"));
    flushSync();
    expect(editor('Edit comment').textContent).toContain('my correction and more');
    await leave();
    expect(loadDraft(issue.key, field)).toBe('Mine my correction and more');
  });
  it('keeps what is written while it is saved', async () => {
    const surface = await edit(' my correction');
    const answer = slow(api.patch);
    press('Edit comment', 'Save');
    await write('Edit comment', ' and more');
    answer.resolve({ id: 'c1' });
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toContain('What you wrote since then is not saved yet.'));
    flushSync();
    // The same editor, and the caret in it: no letter is a shortcut.
    expect(document.activeElement).toBe(surface);
    expect(loadDraft(issue.key, field)).toBe('Mine my correction and more');
    navigate('/projects');
    expect(confirmState.request?.title).toBe('Leave without saving?');
  });
  it.each([['saved', true], ['refused', false]])('that is %s after you went to another issue changes nothing there', async (_, ok) => {
    await bothSeen();
    await edit(' my correction');
    const answer = slow(api.patch);
    press('Edit comment', 'Save');
    props.issueKey = second();
    await shows('Summary 2');
    await vi.waitFor(() => expect(text()).toContain('Nothing here yet.'));
    if (ok) answer.resolve({ id: 'c1' });
    else answer.reject(new Error('offline'));
    await (ok ? vi.waitFor(() => expect(loadDraft(issue.key, field)).toBeNull()) : vi.waitFor(() => expect(toasts.items.at(-1)?.message).toContain(`Your edit on ${issue.key} wasn't saved`)));
    expect(text()).not.toContain('Mine');
    expect(editor('Edit comment')).toBeNull();
    if (!ok) expect(loadDraft(issue.key, field)).toBe('Mine my correction');
  });
  it('that is refused after you left is kept, and you hear of it', async () => {
    await edit(' my correction');
    const answer = slow(api.patch);
    press('Edit comment', 'Save');
    await leave();
    answer.reject(new Error('offline'));
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toContain(`Your edit on ${issue.key} wasn't saved`));
    expect(loadDraft(issue.key, field)).toBe('Mine my correction');
  });
  it('that is saved after you left does not take newer words with it', async () => {
    await edit(' my correction');
    const answer = slow(api.patch);
    press('Edit comment', 'Save');
    await write('Edit comment', ' and more');
    await leave();
    answer.resolve({ id: 'c1' });
    await new Promise((done) => setTimeout(done, 20));
    expect(loadDraft(issue.key, field)).toBe('Mine my correction and more');
  });
  it('is offered again when you are back', async () => {
    await edit(' my correction');
    await leave();
    app = mount(IssueDetail, { target: document.body, props });
    await shows('You have unsaved changes to this comment.');
    button('Continue editing').click();
    await vi.waitFor(() => (flushSync(), expect(editor('Edit comment')?.textContent).toContain('my correction')));
    expect(text()).not.toContain('You have unsaved changes');
  });
  it('that was only opened is nothing unsaved', async () => {
    await edit('');
    await leave();
    expect(loadDraft(issue.key, field)).toBeNull();
  });
  it.each([['someone deletes it', () => emit('comment.deleted')], ['saving finds it deleted', () => (api.patch.mockRejectedValueOnce(notFound()), press('Edit comment', 'Save'))]])('is shown to its writer when %s', async (_, happens) => {
    await edit(' my correction');
    comments = comments.slice(1);
    happens();
    await shows('The comment was deleted. Your change to a comment is kept in this tab');
    expect(text()).toContain('Mine my correction');
    expect(editor('Edit comment')).toBeNull();
    // The rest of the issue goes on.
    expect(editor('Add a comment')).not.toBeNull();
    navigate('/projects');
    expect(confirmState.request).toBeNull();
  });
  it('is not taken for deleted when the comments do not load', async () => {
    await edit(' my correction');
    api.get.mockRejectedValue(new Error('offline'));
    emit('comment.created');
    await new Promise((done) => setTimeout(done, 20));
    flushSync();
    expect(editor('Edit comment').textContent).toContain('my correction');
  });
});

describe('Cancel', () => {
  const open = { Description: async () => (await vi.waitFor(() => (flushSync(), expect(button('Edit description')).toBeTruthy()), { timeout: 4000 }), button('Edit description').click(), write('Description', '')), 'Edit comment': () => edit('') };
  it.each(['Description', 'Edit comment'])('asks before it throws changes away (%s)', async (label) => {
    await open[label]();
    press(label, 'Cancel');
    flushSync();
    expect(confirmState.request).toBeNull();
    expect(editor(label)).toBeNull();

    const surface = await open[label]();
    // Down to the last word, which the editor still has to itself.
    await write(label, ' my last words');
    press(label, 'Cancel');
    expect(confirmState.request).toMatchObject({ title: 'Discard your changes?', danger: true });
    answerConfirm(false);
    await vi.waitFor(() => expect(document.activeElement).toBe(surface));
    expect(editor(label).textContent).toContain('my last words');
    press(label, 'Cancel');
    answerConfirm(true);
    await vi.waitFor(() => (flushSync(), expect(editor(label)).toBeNull()));
    await leave();
    expect(loadDraft(issue.key, label === 'Description' ? 'description' : 'comment-c1')).toBeNull();
  });
});

const ENDS = [
  ['your access ends', () => ((gone = 'project'), emit('revoked')), 'You no longer have access to this project', 'It can’t be saved here any more.'],
  ['tickets are switched off', () => ((project.tickets_enabled = false), emit('project.updated')), 'Issues are off in Oxi', 'It can’t be saved while issues are off.'],
];
const RETURNS = [
  () => ((gone = false), dispatchEvent(new Event('focus'))),
  () => ((project.tickets_enabled = true), emit('project.updated')),
];
describe.each(ENDS)('when %s', (_, happens, says, why) => {
  const back = RETURNS[ENDS.findIndex((e) => e[1] === happens)];
  it('the page of the issue shows what you wrote, and the issue again when that is over', async () => {
    await writeAll();
    happens();
    await shows(`${why} Your description is kept in this tab`);
    await shows('Your comment is kept in this tab');
    expect(text()).toContain(says);
    expect(document.querySelector('.editor')).toBeNull();
    back();
    await shows('You have unsaved changes to the description.');
    expect(text()).toContain('Summary 1');
    expect(text()).not.toContain(says);
    await vi.waitFor(() => (flushSync(), expect(editor('Add a comment').textContent).toContain('my comment')));
  });
  it.each([['list', Project, ''], ['board', Board, '/boards/b1']])('the side panel of the %s stays, and shows what you wrote', async (_, Screen, path) => {
    await leave();
    const at = `/projects/${project.key}${path}`;
    navigate(`${at}?issue=${issue.key}`, { force: true });
    app = mount(Screen, { target: document.body, props: { params: { key: project.key, board: 'b1' } } });
    const panel = () => document.querySelector('.side-panel');
    await writeAll();
    await edit(' my correction');
    happens();
    for (const what of ['Your description', 'Your comment', 'Your change to a comment']) await vi.waitFor(() => (flushSync(), expect(panel().textContent).toContain(`${what} is kept in this tab`)));
    expect(panel().textContent).toContain(says);
    expect(panel().textContent).toContain('my last words');
    expect(panel().textContent).toContain('my comment');
    expect(panel().textContent).toContain('Mine my correction');
    // The screen beside it says the same, and stays until you close the issue.
    expect(document.querySelector(says.startsWith('Issues') && !path ? '.panel h2' : 'h1').textContent.trim()).toBe(says);
    expect(nav.path).toBe(at);
    button('Close', panel()).click();
    await vi.waitFor(() => (flushSync(), expect(panel()).toBeNull()));
    expect(confirmState.request).toBeNull();
    // Closed is closed: a later link finds what any link finds here.
    if (path) {
      navigate(`${at}?issue=${issue.key}`);
      await new Promise((done) => setTimeout(done, 20));
      flushSync();
      expect(panel()).toBeNull();
    }
    if (says.startsWith('Issues') && !path) await vi.waitFor(() => (flushSync(), expect(nav.path).toBe(`/projects/${project.key}/pages`)));
  });
});
it.each([['a project that is not there', () => (gone = 'project'), 'No project called'], ['a project without tickets', () => (project.tickets_enabled = false), '']])('opens no side panel for a link into %s', async (_, happens, says) => {
  await leave();
  issue.key = `N${issue.key}`;
  project.key = `N${project.key}`;
  happens();
  api.get.mockImplementation(async (path) => {
    if (gone) throw notFound();
    if (path.startsWith('/issues/')) throw new ApiError(404, { type: 'tickets_disabled', status: 404 });
    return path === `/projects/${project.key}` ? { ...project } : [];
  });
  navigate(`/projects/${project.key}?issue=${issue.key}`, { force: true });
  app = mount(Project, { target: document.body, props: { params: { key: project.key } } });
  if (says) await shows(says);
  else await vi.waitFor(() => (flushSync(), expect(nav.path).toBe(`/projects/${project.key}/pages`)));
  expect(document.querySelector('.side-panel')).toBeNull();
});
it('a board of a project whose tickets were switched off opens no side panel, and asks for no issue', async () => {
  await leave();
  const at = `/projects/${project.key}/boards/b1`;
  const visit = (query = '') => {
    navigate(`${at}${query}`, { force: true });
    app = mount(Board, { target: document.body, props: { params: { key: project.key, board: 'b1' } } });
  };
  visit();
  await vi.waitFor(() => (flushSync(), expect(projectMeta(project.key).boards).toHaveLength(1)));
  project.tickets_enabled = false;
  emit('project.updated');
  await shows('Issues are off in Oxi');
  await leave();
  api.get.mockClear();
  visit(`?issue=${issue.key}`);
  await settle();
  expect(document.querySelector('.side-panel')).toBeNull();
  expect(api.get.mock.calls.map(([path]) => path).filter((path) => path.startsWith('/issues/'))).toEqual([]);
});
it('finds out by itself, or when asked, that your access is back', async () => {
  await shows('Summary 1');
  gone = 'project';
  emit('revoked');
  await shows('You no longer have access');
  expect(projectMeta(project.key)).toMatchObject({ status: 'missing', project: null });
  // Not yet: nothing flickers.
  dispatchEvent(new Event('focus'));
  expect(projectMeta(project.key).status).toBe('missing');
  await new Promise((done) => setTimeout(done, 10));
  api.list.mockResolvedValue([{ id: project.id, key: project.key, name: 'Oxi' }]);
  gone = false;
  button('Check again').click();
  await shows('Summary 1');
  await vi.waitFor(() => expect(projects.items.map((p) => p.key)).toContain(project.key));
  api.list.mockResolvedValue([]);
});
it.each([['page', 'H1', 'H2'], ['panel', 'H2', 'H3']])('the headings go down one level at a time (%s)', async (mode, first, next) => {
  props.mode = mode;
  await shows('Activity');
  expect(document.getElementById('issue-title').tagName).toBe(first);
  expect(['tl-h', 'links-h'].map((id) => document.getElementById(id).tagName)).toEqual([next, next]);
});
it.each(['someone else changed it', 'the server is away'])('you hear of a description that was refused after you left (%s)', async (why) => {
  await writeAll();
  const answer = slow(api.patch);
  press('Description', 'Save');
  await leave();
  answer.reject(why.startsWith('some') ? new ApiError(409, { type: 'stale', status: 409, current: { ...issue, description: 'Theirs', updated_at: '2026-01-05T00:00:00Z' } }) : new Error('offline'));
  await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toContain(why.startsWith('some') ? `${issue.key} wasn't saved: someone else changed it too. What you wrote is kept in this tab.` : `${issue.key} wasn't updated`));
  expect(loadBasedDraft(issue.key, 'description').text).toContain('my last words');
});
describe('a description that others changed the issue of', () => {
  const refuse = (current) => api.patch.mockRejectedValueOnce(new ApiError(409, { type: 'stale', status: 409, current: { ...issue, ...current, updated_at: '2026-01-05T00:00:00Z' } }));
  it('is sent again when they changed something else', async () => {
    await writeAll();
    refuse({ summary: 'Theirs' });
    api.patch.mockImplementationOnce(async (_, body) => ({ ...issue, ...body, updated_at: '2026-01-06T00:00:00Z' }));
    press('Description', 'Save');
    await vi.waitFor(() => (flushSync(), expect(editor('Description')).toBeNull()));
    expect(api.patch.mock.calls.map((c) => c[1].expected_updated_at)).toEqual([issue.updated_at, '2026-01-05T00:00:00Z']);
  });
  it('is not when they changed the description', async () => {
    await writeAll();
    refuse({ description: 'Theirs' });
    press('Description', 'Save');
    await shows('Theirs');
    expect(api.patch).toHaveBeenCalledTimes(1);
    expect(editor('Description').textContent).toContain('my last words');
  });
});
it('a description saved after you left does not take newer words with it', async () => {
  await writeAll();
  const answer = slow(api.patch);
  press('Description', 'Save');
  const sent = api.patch.mock.lastCall[1].description;
  await write('Description', ' and more');
  await leave();
  answer.resolve({ ...issue, description: sent, updated_at: '2026-01-03T00:00:00Z' });
  await new Promise((done) => setTimeout(done, 20));
  expect(loadBasedDraft(issue.key, 'description').text).toContain('and more');
});
it('a summary given up with Escape is not saved', async () => {
  await vi.waitFor(() => (flushSync(), expect(button('Edit summary: Summary 1')).toBeTruthy()), { timeout: 4000 });
  button('Edit summary: Summary 1').click();
  flushSync();
  const field = document.querySelector('.summary-input');
  field.value = 'Oops';
  field.dispatchEvent(new Event('input', { bubbles: true }));
  field.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
  field.dispatchEvent(new FocusEvent('blur'));
  flushSync();
  expect(api.patch).not.toHaveBeenCalled();
});
it('a new viewer who was writing a comment does not press shortcuts', async () => {
  await new Promise((done) => setTimeout(done, 1100));
  await write('Add a comment', 'my comment');
  project.my_role = 'viewer';
  emit('member.updated');
  await shows('Your comment is kept in this tab');
  const e = new KeyboardEvent('keydown', { key: 'c', bubbles: true, cancelable: true });
  document.body.dispatchEvent(e);
  expect(e.defaultPrevented).toBe(true);
});

describe('the comments of an issue', () => {
  const activity = (answers) => {
    const usual = api.get.getMockImplementation();
    api.get.mockImplementation((path) => (/\/activity/.test(path) && answers.length ? answers.shift()() : usual(path)));
  };
  it('are never those of the issue before, whatever comes late or not at all', async () => {
    await bothSeen();
    await shows('Another');
    const [late, next] = [Promise.withResolvers(), Promise.withResolvers()];
    activity([() => late.promise, () => next.promise]);
    emit('comment.updated');
    flushSync();
    props.issueKey = second();
    await shows('Summary 2');
    expect(document.querySelector('.comment')).toBeNull();
    late.resolve({ items: comments, next_cursor: null });
    await new Promise((done) => setTimeout(done, 10));
    flushSync();
    expect(document.querySelector('.comment')).toBeNull();
    expect(text()).not.toContain('Nothing here yet.');
    next.reject(new Error('offline'));
    await shows('Nothing here yet.');
  });
  it('that failed late do not count for the next issue', async () => {
    await bothSeen();
    await shows('Another');
    const [late, next] = [Promise.withResolvers(), Promise.withResolvers()];
    activity([() => late.promise, () => next.promise]);
    emit('comment.updated');
    flushSync();
    props.issueKey = second();
    await shows('Summary 2');
    late.reject(new Error('offline'));
    await new Promise((done) => setTimeout(done, 10));
    expect(text()).not.toContain('Nothing here yet.');
    next.resolve({ items: [], next_cursor: null });
    await shows('Nothing here yet.');
  });
  it('that are not loaded are not called deleted', async () => {
    await leave();
    saveDraft(issue.key, 'comment-c1', 'my correction');
    activity([() => Promise.reject(new Error('offline'))]);
    app = mount(IssueDetail, { target: document.body, props });
    await shows('Nothing here yet.');
    await new Promise((done) => setTimeout(done, 10));
    expect(text()).not.toContain('was deleted');
  });
});
it('nothing is called unsaved while it is on its way, and another comment is edited', async () => {
  await edit(' my correction');
  const answer = slow(api.patch);
  press('Edit comment', 'Save');
  await edit(' for the other', 'c2');
  await new Promise((done) => setTimeout(done, 10));
  expect(text()).not.toContain('You have unsaved changes');
  answer.resolve({ id: 'c1' });
  await shows('Mine my correction');
  expect(text()).not.toContain('You have unsaved changes');
  expect(editor('Edit comment').textContent).toContain('for the other');
});
it('going back to what a comment was is a change once it is saved', async () => {
  const surface = await edit(' my correction');
  const answer = slow(api.patch);
  press('Edit comment', 'Save');
  await write('Edit comment', ' and more');
  answer.resolve({ id: 'c1' });
  await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toContain('not saved yet'));
  surface.focus();
  getSelection().selectAllChildren(surface);
  document.dispatchEvent(new Event('selectionchange'));
  paste(surface, 'Mine');
  await leave();
  expect(loadDraft(issue.key, 'comment-c1')).toBe('Mine');
});
it('letters typed into a comment that is deleted are not shortcuts', async () => {
  await new Promise((done) => setTimeout(done, 1100));
  await edit(' my correction');
  comments = comments.slice(1);
  emit('comment.deleted');
  await shows('The comment was deleted.');
  const e = new KeyboardEvent('keydown', { key: 'c', bubbles: true, cancelable: true });
  document.body.dispatchEvent(e);
  expect(e.defaultPrevented).toBe(true);
});
it('the last words of a description stay with its issue when another one is shown', async () => {
  await bothSeen();
  await vi.waitFor(() => (flushSync(), expect(button('Edit description')).toBeTruthy()));
  button('Edit description').click();
  await write('Description', ' my last words');
  props.issueKey = second();
  flushSync();
  expect(loadBasedDraft(issue.key, 'description')).toMatchObject({ text: expect.stringContaining('my last words'), base: { text: 'Text' } });
  await new Promise((done) => setTimeout(done, 250));
  expect(loadBasedDraft(second(), 'description')).toBeNull();
  expect(editor('Description')).toBeNull();
});
it.each([['is deleted', () => ((comments = comments.slice(1)), emit('comment.deleted'))], ['may not be changed any more', () => ((project.my_role = 'viewer'), emit('member.updated'))]])('letters that only the browser has yet are kept when a comment %s', async (_, happens) => {
  const surface = await edit('');
  const paragraph = surface.querySelector('p');
  paragraph.firstChild.data += ' LAST';
  getSelection().collapse(paragraph.firstChild, paragraph.firstChild.data.length);
  happens();
  await shows('is kept in this tab');
  expect(text()).toContain('Mine LAST');
});

/** Write other words in place of all that is in an editor. */
async function writeOver(label, words) {
  const surface = await write(label, '');
  surface.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', ctrlKey: true, bubbles: true, cancelable: true }));
  paste(surface, words);
  return surface;
}
const back = async () => {
  app = mount(IssueDetail, { target: document.body, props });
  await shows('Summary 1');
  await vi.waitFor(() => (flushSync(), expect(document.querySelector('.comment')).not.toBeNull()));
};
/** The text of an editor, or what stands there while it loads. */
const written = (label) => (flushSync(), (editor(label)?.querySelector('.ProseMirror, textarea')?.value ?? editor(label)?.querySelector('.ProseMirror, .markdown')?.textContent ?? '').trim());

/** Whether closing the tab would ask. */
const asks = () => {
  const closing = new Event('beforeunload', { cancelable: true });
  dispatchEvent(closing);
  return closing.defaultPrevented;
};
const nothingUnsaved = (kept) => {
  expect(kept()).toBeNull();
  expect(asks()).toBe(false);
  expect(text()).not.toContain('unsaved');
};
/** Saved while someone was away who then went on editing. */
const goOn = async () => {
  await back();
  await vi.waitFor(() => (flushSync(), expect(button('Continue editing')).toBeTruthy()));
  button('Continue editing').click();
};

{
  let sent;
  let now;
  const kept = () => loadBasedDraft(issue.key, 'description');
  inAnyOrder('a description', {
    send: async () => {
      await vi.waitFor(() => (flushSync(), expect(button('Edit description')).toBeTruthy()), { timeout: 4000 });
      button('Edit description').click();
      await write('Description', ' my last words');
      sent = slow(api.patch);
      press('Description', 'Save');
      now = { ...issue, description: api.patch.mock.lastCall[1].description, updated_at: '2026-01-03T00:00:00Z' };
    },
    answer: () => sent.resolve(structuredClone(now)),
    event: () => (Object.assign(issue, now), emit('issue.updated', { actor_id: 'u1', fields: ['description'] })),
    leave,
    back: async () => {
      await goOn();
      await vi.waitFor(() => (flushSync(), expect(written('Description')).toContain('my last words')));
    },
    saved: () => {
      nothingUnsaved(kept);
      expect(text()).toContain('my last words');
    },
    gone: () => expect(kept()).toBeNull(),
    more: () => write('Description', ' and more'),
    rest: () => {
      expect(written('Description')).toContain('and more');
      expect(kept()).toMatchObject({ text: expect.stringContaining('and more'), base: { text: now.description, updatedAt: now.updated_at } });
    },
    replace: () => write('Description', ' and other words'),
    kept: async () => {
      expect(written('Description')).toContain('and other words');
      await leave();
      expect(kept().text).toContain('and other words');
    },
  });
}
{
  let sent;
  const field = 'comment-c1';
  const kept = () => loadDraft(issue.key, field);
  inAnyOrder('an edited comment', {
    send: async () => {
      await edit(' my correction');
      sent = slow(api.patch);
      press('Edit comment', 'Save');
    },
    answer: () => sent.resolve({ id: 'c1' }),
    event: () => {
      comments = comments.map((c) => (c.id === 'c1' ? { ...c, body: 'Mine my correction', edited_at: '2026-01-03T00:00:00Z' } : c));
      emit('comment.updated');
    },
    leave,
    back,
    saved: () => {
      nothingUnsaved(kept);
      expect(editor('Edit comment')).toBeNull();
    },
    gone: () => expect(kept()).toBeNull(),
    more: () => write('Edit comment', ' and more'),
    rest: () => {
      expect(written('Edit comment')).toBe('Mine my correction and more');
      expect(kept()).toBe('Mine my correction and more');
    },
    replace: async () => (button('Continue editing').click(), await write('Edit comment', ' and other words')),
    kept: async () => {
      expect(written('Edit comment')).toBe('Mine my correction and other words');
      await leave();
      expect(kept()).toBe('Mine my correction and other words');
    },
  });
  it('an edit that was saved while you were away is nothing unsaved, also when you went on', async () => {
    await edit(' my correction');
    sent = slow(api.patch);
    press('Edit comment', 'Save');
    await leave();
    await goOn();
    await write('Edit comment', '');
    expect(asks()).toBe(true);
    comments = comments.map((c) => (c.id === 'c1' ? { ...c, body: 'Mine my correction' } : c));
    sent.resolve({ id: 'c1' });
    emit('comment.updated');
    await settle();
    nothingUnsaved(kept);
  });
}
{
  let sent;
  const posted = () => ({ kind: 'comment', id: 'c9', at: '2026-01-03T00:00:00Z', actor: ada, body: 'my comment' });
  inAnyOrder('a comment', {
    send: async () => {
      await write('Add a comment', 'my comment');
      sent = slow(api.post);
      press('Add a comment', 'Comment');
      comments = [...comments, posted()];
    },
    answer: () => sent.resolve({ id: 'c9', created_at: '2026-01-03T00:00:00Z', author: ada, body: 'my comment' }),
    event: () => emit('comment.created'),
    leave,
    back,
    saved: async () => {
      await vi.waitFor(() => (flushSync(), expect(document.querySelectorAll('#comment-c9')).toHaveLength(1)));
      expect(written('Add a comment')).toBe('');
      expect(loadDraft(issue.key, 'comment')).toBeNull();
      // Free for the next one.
      expect(button('Comment', editor('Add a comment')).disabled).toBe(false);
    },
    gone: () => expect(loadDraft(issue.key, 'comment')).toBeNull(),
    more: () => write('Add a comment', ' and the next'),
    rest: () => {
      expect(written('Add a comment')).toBe('and the next');
      expect(loadDraft(issue.key, 'comment').trim()).toBe('and the next');
    },
    replace: () => writeOver('Add a comment', 'other words'),
    kept: async () => {
      expect(written('Add a comment')).toBe('other words');
      expect(loadDraft(issue.key, 'comment')).toBe('other words');
      await leave();
      expect(loadDraft(issue.key, 'comment')).toBe('other words');
    },
  });
}
const commented = () => api.post.mock.calls.map((c) => c[0]).filter((path) => path.endsWith('/comments'));
it('a comment refused while you were away is in the box again', async () => {
  await write('Add a comment', 'my comment');
  const sent = slow(api.post);
  press('Add a comment', 'Comment');
  await leave();
  await back();
  // Not twice: it is on its way.
  expect(button('Comment', editor('Add a comment')).disabled || editor('Add a comment').querySelector('[aria-busy="true"]')).toBeTruthy();
  sent.reject(new ApiError(422, {}));
  await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toContain(`Your comment on ${issue.key} wasn't posted`));
  await settle();
  expect(written('Add a comment')).toBe('my comment');
  expect(commented()).toHaveLength(1);
  press('Add a comment', 'Comment');
  expect(commented()).toHaveLength(2);
});
it('a comment posted after you left leaves what you wrote behind it', async () => {
  await write('Add a comment', 'my comment');
  const sent = slow(api.post);
  press('Add a comment', 'Comment');
  await write('Add a comment', ' and the next');
  await leave();
  sent.resolve({ id: 'c9', created_at: '2026-01-03T00:00:00Z', author: ada, body: 'my comment' });
  await settle();
  expect(loadDraft(issue.key, 'comment').trim()).toBe('and the next');
});
it('a comment on its way keeps no other issue from its own', async () => {
  await bothSeen();
  await write('Add a comment', 'my comment');
  slow(api.post);
  press('Add a comment', 'Comment');
  props.issueKey = second();
  await shows('Summary 2');
  await write('Add a comment', 'for the second');
  press('Add a comment', 'Comment');
  expect(commented()).toEqual([`/issues/${issue.key}/comments`, `/issues/${second()}/comments`]);
});
it.each([['Your comment', async () => (await write('Add a comment', 'my comment'), press('Add a comment', 'Comment')), 'post', () => ({ id: 'c9', author: ada, body: 'my comment', created_at: '2026-01-03T00:00:00Z' })], ['Your change to a comment', async () => (await edit(' my correction'), press('Edit comment', 'Save')), 'patch', () => ({ id: 'c1' })]])('is not called kept once it has arrived, though your rights ended meanwhile (%s)', async (what, send, call, made) => {
  const sent = slow(api[call]);
  await send();
  project.my_role = 'viewer';
  emit('member.updated');
  await shows(`${what} is kept in this tab`);
  sent.resolve(made());
  await vi.waitFor(() => expect(text()).not.toContain('is kept in this tab'));
});
it('a comment stays, though a list asked for before it arrives late', async () => {
  await write('Add a comment', 'my comment');
  const usual = api.get.getMockImplementation();
  const late = Promise.withResolvers();
  api.get.mockImplementation((path) => (/\/activity/.test(path) ? (api.get.mockImplementation(usual), late.promise) : usual(path)));
  emit('comment.updated');
  flushSync();
  const before = { items: comments, next_cursor: null };
  api.post.mockImplementationOnce(async () => ((comments = [...comments, { kind: 'comment', id: 'c9', at: '2026-01-03T00:00:00Z', actor: ada, body: 'my comment' }]), { id: 'c9', author: ada, body: 'my comment', created_at: '2026-01-03T00:00:00Z' }));
  press('Add a comment', 'Comment');
  await vi.waitFor(() => (flushSync(), expect(document.getElementById('comment-c9')).not.toBeNull()));
  late.resolve(before);
  await settle();
  expect(document.getElementById('comment-c9')).not.toBeNull();
});
it('a deleted comment stays away, though a list asked for before it arrives late', async () => {
  await vi.waitFor(() => (flushSync(), expect(document.getElementById('comment-c1')).not.toBeNull()));
  const late = Promise.withResolvers();
  const usual = api.get.getMockImplementation();
  api.get.mockImplementation((path) => (/\/activity/.test(path) ? late.promise : usual(path)));
  const before = { items: comments, next_cursor: null };
  const sent = slow(api.delete);
  button('Delete comment', document.getElementById('comment-c1')).click();
  // The list from before the deletion arrives first, then the answer to it.
  emit('comment.updated');
  flushSync();
  late.resolve(before);
  await settle();
  sent.resolve();
  await settle();
  expect(document.getElementById('comment-c1')).toBeNull();
  expect(document.getElementById('comment-c2')).not.toBeNull();
});
it.each([[false, 'c1 c2'], [true, '']])('a comment that could not be deleted is back in its place, and only at its issue (left: %s)', async (left, shown) => {
  await bothSeen();
  await vi.waitFor(() => (flushSync(), expect(document.getElementById('comment-c1')).not.toBeNull()));
  const sent = slow(api.delete);
  button('Delete comment', document.getElementById('comment-c1')).click();
  flushSync();
  expect(document.getElementById('comment-c1')).toBeNull();
  if (left) props.issueKey = second();
  if (left) await vi.waitFor(() => expect(text()).toContain('Nothing here yet.'));
  sent.reject(new Error('offline'));
  await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toContain("wasn't deleted"));
  flushSync();
  expect([...document.querySelectorAll('.comment')].map((c) => c.id.replace('comment-', '')).join(' ')).toBe(shown);
});
it.each([['Description', async () => { await writeAll(); press('Description', 'Save'); }], ['Edit comment', async () => { await edit(' my correction'); press('Edit comment', 'Save'); }]])('Cancel during a save says what it means (%s)', async (label, send) => {
  slow(api.patch);
  await send();
  press(label, 'Cancel');
  expect(confirmState.request).toMatchObject({ title: 'Stop editing?', body: expect.stringContaining('still being saved') });
});
it('"Keep editing" a description puts the caret back', async () => {
  await writeAll();
  press('Description', 'Cancel');
  document.activeElement.blur();
  answerConfirm(false);
  await vi.waitFor(() => expect(editor('Description').contains(document.activeElement)).toBe(true));
});
it('a question about one description does not close another', async () => {
  await bothSeen();
  await writeAll();
  press('Description', 'Cancel');
  props.issueKey = second();
  await shows('Summary 2');
  await vi.waitFor(() => (flushSync(), expect(button('Edit description')).toBeTruthy()));
  button('Edit description').click();
  await write('Description', ' for the second');
  answerConfirm(true);
  await settle();
  expect(written('Description')).toContain('for the second');
});
it('Retry sends a description only where it is still written', async () => {
  await bothSeen();
  await writeAll();
  const refused = slow(api.patch);
  press('Description', 'Save');
  refused.reject(new ApiError(503, { type: 'unavailable', status: 503, detail: 'away' }));
  await vi.waitFor(() => expect(toasts.items.at(-1)?.action?.label).toBe('Retry'));
  const { run } = toasts.items.at(-1).action;
  props.issueKey = second();
  await shows('Summary 2');
  run();
  expect(api.patch).toHaveBeenCalledTimes(1);
});
it('someone writing on an issue that is deleted does not press shortcuts', async () => {
  await new Promise((done) => setTimeout(done, 1100));
  await write('Add a comment', 'my comment');
  gone = true;
  emit('issue.deleted');
  await shows('Your comment is kept in this tab');
  const e = new KeyboardEvent('keydown', { key: 'c', bubbles: true, cancelable: true });
  document.body.dispatchEvent(e);
  expect(e.defaultPrevented).toBe(true);
});
it('a description refused while you were back at it is still unsaved', async () => {
  await writeAll();
  const sent = slow(api.patch);
  press('Description', 'Save');
  await leave();
  await goOn();
  await write('Description', '');
  // Asked again meanwhile: the store shows what is on its way as if it were there.
  Object.assign(issue, { priority: 'high', updated_at: '2026-01-03T00:00:00Z' });
  emit('issue.updated', { fields: ['priority'] });
  await settle();
  sent.reject(new Error('offline'));
  await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toContain(`${issue.key} wasn't updated`));
  await settle();
  expect(loadBasedDraft(issue.key, 'description').text).toContain('my last words');
  expect(asks()).toBe(true);
});
it('a description that was saved already is no conflict with itself', async () => {
  await writeAll();
  api.patch.mockImplementationOnce(async (_, body) => { throw new ApiError(409, { type: 'stale', status: 409, current: { ...issue, description: body.description, updated_at: '2026-01-05T00:00:00Z' } }); });
  press('Description', 'Save');
  await vi.waitFor(() => (flushSync(), expect(editor('Description')).toBeNull()));
  expect(api.patch).toHaveBeenCalledTimes(1);
  expect(loadBasedDraft(issue.key, 'description')).toBeNull();
});
it('two descriptions on their way do not free each other', async () => {
  await bothSeen();
  await writeAll();
  const first = slow(api.patch);
  press('Description', 'Save');
  props.issueKey = second();
  await shows('Summary 2');
  await vi.waitFor(() => (flushSync(), expect(button('Edit description')).toBeTruthy()));
  button('Edit description').click();
  await write('Description', ' for the second');
  slow(api.patch);
  press('Description', 'Save');
  first.resolve({ ...issue, description: 'x', updated_at: '2026-01-03T00:00:00Z' });
  await settle();
  expect(button('Save', editor('Description')).disabled).toBe(true);
});
it.each([
  ['a link', 'links', 'delete', () => button('Remove link to X-9'), [{ id: 'l1', kind: 'blocks', issue: { id: 'x', key: 'X-9', summary: 'Linked', status } }], [], 'X-9'],
  ['watching', 'watchers', 'post', () => button('Watch'), [], [{ id: 'u9', username: 'grace', display_name: 'Grace' }], 'nobody watches'],
])('what is refused after you went to another issue changes nothing there (%s)', async (_, section, call, press, here, there, wrong) => {
  const usual = api.get.getMockImplementation();
  api.get.mockImplementation(async (path) => (path.endsWith(`/${section}`) ? (path.includes(`/${issue.key}/`) ? here : there) : usual(path)));
  await leave();
  app = mount(IssueDetail, { target: document.body, props });
  await bothSeen();
  await vi.waitFor(() => (flushSync(), expect(press()).toBeTruthy()), { timeout: 4000 });
  const sent = slow(api[call]);
  press().click();
  props.issueKey = second();
  await shows('Summary 2');
  await settle();
  sent.reject(new Error('offline'));
  await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toMatch(/^Couldn't/));
  flushSync();
  if (section === 'links') expect(text()).not.toContain(wrong);
  else expect(document.querySelector('.watchers [role=list]')?.getAttribute('aria-label')).toBe('1 watching');
});

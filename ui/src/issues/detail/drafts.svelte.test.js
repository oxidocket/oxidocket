// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

// Text that was not sent is kept, to the last key, however someone leaves:
// what counts is the stored draft.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeAll, beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest';
import { modelModals } from '../../components/__fixtures__/modal.js';
import { fakeLayout } from '../../editor/testing.js';
import { answerConfirm } from '../../state/confirm.svelte.js';
import { clearAllDrafts, draftFields, loadBasedDraft, loadDraft, setDraftOwner } from '../../lib/drafts.js';
import { issueStore } from '../../state/issues.svelte.js';
import { contextCommands } from '../../state/registry.svelte.js';
import { session } from '../../state/session.svelte.js';
import { toasts } from '../../state/toasts.svelte.js';
import { api } from '../../lib/api.js';
import IssueDetail from './IssueDetail.svelte';

const keys = ['OXI-1', 'OXI-2'];
const ada = { id: 'u1', username: 'ada', display_name: 'Ada', avatar_url: null };
const comment = { kind: 'comment', id: 'c1', at: '2026-01-01T00:00:00Z', actor: ada, body: 'Mine' };
const other = { ...comment, id: 'c2', body: 'Another' };
const type = { id: 't1', name: 'Task', icon: 'check', color: '#888888', level: 0 };
const status = { id: 's1', name: 'Open', category: 'todo', position: 0 };
const issue = (key) => ({
  id: key, key, project_key: 'OXI', summary: `Summary of ${key}`, description: 'Text', type, status, priority: 'medium', labels: [],
  assignee: null, reporter: ada, parent: null, due_date: null, estimate: null, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-02T00:00:00Z',
});
/** The server, as far as an issue needs it. */
function answer(path) {
  const key = /^\/issues\/([A-Z]+-\d+)/.exec(path)?.[1];
  if (/\/activity/.test(path)) return { items: key === keys[0] ? [comment, other] : [], next_cursor: null };
  if (/\/(links|watchers|members|issue-types)$/.test(path)) return [];
  if (/\/workflow$/.test(path)) return { statuses: [status], transitions: [], restricted: false, version: 1 };
  if (/\/issues\?/.test(path)) return { items: [], next_cursor: null };
  if (key) return issue(key);
  if (path === '/projects/OXI') return { id: 'p1', key: 'OXI', name: 'Oxi', my_role: 'member', is_archived: false };
  return [];
}
let refusal;
vi.mock(import('../../lib/api.js'), async (original) => {
  const actual = await original();
  return { ...actual, api: { ...actual.api, get: vi.fn(async (path) => structuredClone(answer(path))), patch: vi.fn(() => refusal.promise) } };
});

beforeAll(() => {
  modelModals();
  fakeLayout();
  Element.prototype.showPopover ??= () => {};
  Element.prototype.scrollIntoView ??= () => {};
  window.matchMedia ??= () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
  Object.assign(session, { status: 'authed', user: { ...ada, is_admin: false } });
  setDraftOwner(ada.id);
});

let app;
const props = $state({ issueKey: '', mode: 'page' });
beforeEach(() => {
  clearAllDrafts();
  props.issueKey = keys[0];
  app = mount(IssueDetail, { target: document.body, props });
});
const leave = async () => {
  if (app) await unmount(app);
  app = null;
};
afterEach(async () => {
  await leave();
  document.body.replaceChildren();
});

const button = (name) => [...document.querySelectorAll('button')].find((b) => (b.getAttribute('aria-label') ?? b.textContent.trim()) === name);
const editor = (label) => document.querySelector(`.editor[aria-label="${label}"]`);
/** Open the rich surface of an editor and return what types into it. */
async function writer(label) {
  await vi.waitFor(() => expect(editor(label)).not.toBeNull(), { timeout: 4000 });
  editor(label).querySelector('textarea, .text[tabindex]')?.focus();
  const surface = await vi.waitFor(() => editor(label).querySelector('.rich:not([hidden]) .ProseMirror') ?? Promise.reject(new Error('not ready')), { timeout: 4000 });
  return (text) => {
    surface.focus();
    const data = new Event('paste', { bubbles: true, cancelable: true });
    data.clipboardData = { getData: (type) => (type === 'text/plain' ? text : ''), files: [], types: ['text/plain'] };
    surface.dispatchEvent(data);
  };
}

it('keeps a comment typed just before leaving', async () => {
  const write = await writer('Add a comment');
  write('first part');
  await vi.waitFor(() => expect(loadDraft(keys[0], 'comment')?.trim()).toBe('first part'));
  write(' LAST');
  await leave();
  expect(loadDraft(keys[0], 'comment').trim()).toBe('first part LAST');
});

it('keeps a description typed just before leaving, with the version it is based on', async () => {
  await vi.waitFor(() => expect(button('Edit description')).toBeTruthy());
  button('Edit description').click();
  const write = await writer('Description');
  write(' LAST');
  await leave();
  const kept = loadBasedDraft(keys[0], 'description');
  expect(kept.text).toContain(' LAST');
  expect(kept.base).toEqual({ updatedAt: issue(keys[0]).updated_at, text: 'Text' });
});

describe('a copy from a list, without the description', () => {
  const later = '2026-01-03T00:00:00Z';
  const editKey = () => contextCommands().find((c) => c.id === 'issue-edit-description').run();
  /** Press a key. Whether it was taken for the description. */
  const type = (key, at = document.body) => !at.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));
  const settled = async () => {
    await new Promise((done) => setTimeout(done, 50));
    flushSync();
  };
  /** The store gets a short copy; the whole issue comes when `arrive` is called. */
  async function short() {
    await vi.waitFor(() => expect(button('Edit description')).toBeTruthy());
    let arrive, fail;
    const whole = new Promise((resolve, reject) => {
      arrive = () => resolve({ ...issue(keys[0]), description: 'Their text', updated_at: later });
      fail = () => reject(new Error('offline'));
    });
    const usual = api.get.getMockImplementation();
    api.get.mockImplementation((path) => (path === `/issues/${keys[0]}` ? whole : usual(path)));
    onTestFinished(() => {
      api.get.mockImplementation(usual);
      issueStore.clear();
    });
    const { description: _, ...copy } = issue(keys[0]);
    issueStore.put({ ...copy, updated_at: later });
    flushSync();
    return { arrive, fail };
  }

  it('opens for editing only with the text, and keeps what is typed until then', async () => {
    const { arrive } = await short();
    editKey();
    flushSync();
    expect(editor('Description')).toBeNull();
    expect(type('X')).toBe(true);
    arrive();
    await writer('Description');
    await vi.waitFor(() => expect(editor('Description').textContent).toContain('X'));
    expect(editor('Description').textContent).toContain('Their text');
    await leave();
    expect(loadBasedDraft(keys[0], 'description').base).toEqual({ updatedAt: later, text: 'Their text' });
  });

  it('takes nothing that is typed elsewhere, and leaves the focus there', async () => {
    const { arrive } = await short();
    editKey();
    type('X');
    const other = document.body.appendChild(document.createElement('input'));
    onTestFinished(() => other.remove());
    other.focus();
    expect(type('Y', other)).toBe(false);
    arrive();
    await settled();
    expect(editor('Description')).toBeNull();
    expect(document.activeElement).toBe(other);
    // They are told that what was meant for the description is kept, and find it there.
    expect(toasts.items.at(-1)?.message).toBe(`You left the description of ${keys[0]}. What you typed is kept for when you edit it.`);
    editKey();
    await writer('Description');
    await vi.waitFor(() => expect(editor('Description').textContent).toContain('X'));
    expect(editor('Description').textContent).not.toContain('Y');
  });

  it.each([['a click', () => document.body.dispatchEvent(new Event('pointerdown', { bubbles: true }))], ['the Tab key', () => type('Tab')]])('stops taking keys after %s', async (_, go) => {
    await short();
    editKey();
    expect(type('X')).toBe(true);
    go();
    expect(type('Y')).toBe(false);
  });

  it('keeps what was typed if the text does not come', async () => {
    const { fail } = await short();
    editKey();
    type('X');
    fail();
    await settled();
    expect(editor('Description')).toBeNull();
    expect(type('Y')).toBe(false);
    issueStore.put({ ...issue(keys[0]), description: 'Their text', updated_at: later });
    flushSync();
    editKey();
    await writer('Description');
    await vi.waitFor(() => expect(editor('Description').textContent).toContain('X'));
    expect(editor('Description').textContent).toContain('Their text');
    await leave();
    expect(draftFields(keys[0])).toEqual(['description']);
  });

  it('does not open if the text does not come', async () => {
    const { fail } = await short();
    editKey();
    fail();
    await settled();
    expect(editor('Description')).toBeNull();
    expect(loadBasedDraft(keys[0], 'description')).toBeNull();
  });

  it('does not take a cleared text for a saved one', async () => {
    await vi.waitFor(() => expect(button('Edit description')).toBeTruthy());
    button('Edit description').click();
    await writer('Description');
    const surface = editor('Description').querySelector('.ProseMirror');
    surface.focus();
    const press = (init) => surface.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init }));
    press({ key: 'a', keyCode: 65, ctrlKey: true });
    press({ key: 'Backspace', keyCode: 8 });
    await vi.waitFor(() => expect(surface.textContent).toBe(''));
    await new Promise((done) => setTimeout(done, 250));
    refusal = { promise: new Promise(() => {}) };
    const { description: _, ...copy } = issue(keys[0]);
    issueStore.put({ ...copy, updated_at: later });
    flushSync();
    onTestFinished(() => issueStore.clear());
    button('Save').click();
    await vi.waitFor(() => expect(api.patch).toHaveBeenCalled());
    const sent = api.patch.mock.lastCall[1];
    expect(sent.description.trim()).toBe('');
    expect(sent.expected_updated_at).toBe(issue(keys[0]).updated_at);
  });
});
it('keeps the last words with the issue they were written for', async () => {
  const goTo = async (key) => {
    props.issueKey = key;
    await vi.waitFor(() => expect(document.body.textContent).toContain(`Summary of ${key}`));
    return writer('Add a comment');
  };
  // Both have been seen: going from one to the other leaves the editor in place.
  await goTo(keys[1]);
  const write = await goTo(keys[0]);
  const surface = editor('Add a comment');
  write('for the first');
  props.issueKey = keys[1];
  flushSync();
  expect(editor('Add a comment')).toBe(surface);
  expect(loadDraft(keys[0], 'comment')?.trim()).toBe('for the first');
  await new Promise((done) => setTimeout(done, 250));
  expect(loadDraft(keys[1], 'comment')).toBeNull();
  expect(surface.querySelector('.ProseMirror').textContent).toBe('');
});

it('keeps an edited comment, and forgets it when cancelled', async () => {
  const field = `comment-${comment.id}`;
  const edit = async () => {
    await vi.waitFor(() => expect(document.getElementById(field)).not.toBeNull(), { timeout: 4000 });
    [...document.getElementById(field).querySelectorAll('button')].find((b) => /^Edit/.test(b.getAttribute('aria-label') ?? '')).click();
    return writer('Edit comment');
  };
  (await edit())(' LAST');
  await leave();
  expect(loadDraft(keys[0], field)).toContain('LAST');

  app = mount(IssueDetail, { target: document.body, props });
  (await edit())(' more');
  button('Cancel').click();
  answerConfirm(true);
  await new Promise((done) => setTimeout(done, 250));
  expect(document.querySelector('.editor[aria-label="Edit comment"]')).toBeNull();
  expect(loadDraft(keys[0], field)).toBeNull();
});

it.each([['ready', 'paste'], ['with a letter only the browser has yet', 'dom'], ['still loading', 'load']])('keeps the edit of one comment out of the next (editor %s)', async (_, how) => {
  const edit = (id) => [...document.getElementById(`comment-${id}`).querySelectorAll('button')].find((b) => /^Edit/.test(b.getAttribute('aria-label') ?? '')).click();
  await vi.waitFor(() => expect(document.getElementById(`comment-${other.id}`)).not.toBeNull(), { timeout: 4000 });
  edit(comment.id);
  if (how === 'paste') (await writer('Edit comment'))(' LAST');
  else if (how === 'dom') {
    await writer('Edit comment');
    // A browser changes the page first; the editor hears of it a moment later.
    const text = editor('Edit comment').querySelector('.ProseMirror p').firstChild;
    text.data += ' LAST';
    getSelection().collapse(text, text.data.length);
  } else {
    flushSync();
    editor('Edit comment').querySelector('[aria-busy]').dispatchEvent(new KeyboardEvent('keydown', { key: 'L', bubbles: true, cancelable: true }));
  }
  edit(other.id);
  await writer('Edit comment');
  expect(editor('Edit comment').querySelector('.ProseMirror').textContent).toBe('Another');
  expect(loadDraft(keys[0], `comment-${comment.id}`)).toMatch(how === 'load' ? /L$/ : /LAST$/);
  expect(loadDraft(keys[0], `comment-${other.id}`) ?? 'Another').toBe('Another');
});

const press = (id, name) => [...document.getElementById(`comment-${id}`).querySelectorAll('button')].find((b) => (b.getAttribute('aria-label') ?? b.textContent).trim().startsWith(name)).click();

it('keeps both edits when a comment cannot be saved while the next one is edited', async () => {
  refusal = Promise.withResolvers();
  await vi.waitFor(() => expect(document.getElementById(`comment-${other.id}`)).not.toBeNull(), { timeout: 4000 });
  press(comment.id, 'Edit');
  (await writer('Edit comment'))(' FIRST');
  press(comment.id, 'Save');
  flushSync();
  press(other.id, 'Edit');
  (await writer('Edit comment'))(' SECOND');
  refusal.reject(new Error('offline'));
  // It waits at its comment; nothing moves under the one who is writing.
  await vi.waitFor(() => expect(document.getElementById(`comment-${comment.id}`).textContent).toContain('You have unsaved changes to this comment.'));
  expect(document.querySelector(`#comment-${other.id} .ProseMirror`).textContent).toBe('Another SECOND');
  await new Promise((done) => setTimeout(done, 250));
  expect(loadDraft(keys[0], `comment-${comment.id}`)).toBe('Mine FIRST');
  expect(loadDraft(keys[0], `comment-${other.id}`)).toBe('Another SECOND');
});

it('keeps an edit that could not be saved with its own issue', async () => {
  refusal = Promise.withResolvers();
  await vi.waitFor(() => expect(document.getElementById(`comment-${comment.id}`)).not.toBeNull(), { timeout: 4000 });
  press(comment.id, 'Edit');
  (await writer('Edit comment'))(' FIRST');
  press(comment.id, 'Save');
  props.issueKey = keys[1];
  await vi.waitFor(() => expect(document.body.textContent).toContain(`Summary of ${keys[1]}`));
  refusal.reject(new Error('offline'));
  await vi.waitFor(() => expect(loadDraft(keys[0], `comment-${comment.id}`)).toBe('Mine FIRST'));
  expect(document.getElementById(`comment-${comment.id}`)).toBeNull();
});

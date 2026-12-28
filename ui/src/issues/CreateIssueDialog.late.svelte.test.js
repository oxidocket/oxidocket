// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Creating an issue before the editor is loaded, or without it.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { modelModals } from '../components/__fixtures__/modal.js';
import { rememberMode } from '../editor/mode.js';
import { fakeLayout } from '../editor/testing.js';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(async () => []), list: vi.fn(async () => []), post: vi.fn(async () => ({ id: 'i', key: 'OXI-1', summary: 'First', description: '', updated_at: '2026-01-02T00:00:00Z', status: { id: 's' }, type: { id: 't' }, labels: [] })) } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));
vi.mock('../editor/late.js', () => ({ loadEditor: vi.fn() }));

const { api } = await import('../lib/api.js');
const { loadEditor } = await import('../editor/late.js');
const { default: RichEditor } = await import('../editor/RichEditor.svelte');
const { answerConfirm } = await import('../state/confirm.svelte.js');
const { openCreateIssue } = await import('../state/issueUi.svelte.js');
const { projects } = await import('../state/projects.svelte.js');
const { session } = await import('../state/session.svelte.js');
const { default: CreateIssueDialog } = await import('./CreateIssueDialog.svelte');

const project = { id: 'p', key: 'OXI', name: 'Oxi', my_role: 'member', is_archived: false, tickets_enabled: true };
let app, arrives, fails;
beforeEach(async () => {
  modelModals();
  fakeLayout();
  rememberMode('source');
  Object.assign(session, { status: 'authed', user: { id: 'u1', username: 'ada', display_name: 'Ada' } });
  Object.assign(projects, { status: 'ready', items: [project] });
  vi.mocked(api.list).mockResolvedValue([project]);
  vi.mocked(loadEditor).mockImplementation(() => new Promise((ok, no) => ([arrives, fails] = [() => ok(RichEditor), no])));
  app = mount(CreateIssueDialog, { target: document.body });
  openCreateIssue({ projectKey: 'OXI' });
  flushSync();
  await vi.waitFor(() => expect(loadEditor).toHaveBeenCalled());
});
afterEach(async () => {
  answerConfirm(false);
  await unmount(app);
  document.body.replaceChildren();
  vi.clearAllMocks();
});
const area = () => /** @type {HTMLTextAreaElement} */ (document.querySelector('dialog[open] textarea'));
const editor = () => document.querySelector('dialog[open] .editor');
function write(words) {
  area().focus();
  area().value += words;
  area().dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
}
const settled = async () => (await new Promise((r) => setTimeout(r, 30)), flushSync());

it('goes on in the editor with what was written, and the focus', async () => {
  write('Typed early');
  arrives();
  await settled();
  expect(editor()).not.toBeNull();
  expect(area().value).toBe('Typed early');
  expect(editor().contains(document.activeElement)).toBe(true);
});

it('leaves the focus where it is', async () => {
  const summary = document.activeElement;
  expect(summary?.closest('.summary')).not.toBeNull();
  arrives();
  await settled();
  expect(editor()).not.toBeNull();
  expect(document.activeElement).toBe(summary);
});

it.each([
  ['in the middle of the text', () => area().setSelectionRange(2, 2)],
  ['a word that is being composed', () => area().dispatchEvent(new Event('compositionstart', { bubbles: true }))],
])('waits while someone writes %s', async (_, begin) => {
  write('Typed early');
  begin();
  arrives();
  await settled();
  expect(editor()).toBeNull();
  area().dispatchEvent(new Event('compositionend', { bubbles: true }));
  area().blur();
  await settled();
  expect(editor()).not.toBeNull();
  expect(area().value).toBe('Typed early');
});

it('creates an issue from the plain field when the editor cannot be loaded', async () => {
  write('Plain *words*');
  fails(new Error('offline'));
  await settled();
  expect(document.querySelector('dialog[open]')?.textContent).toContain('The rich editor could not be loaded');
  const summary = /** @type {HTMLInputElement} */ (document.querySelector('dialog[open] .summary input'));
  summary.value = 'Offline';
  summary.dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
  document.querySelector('form')?.requestSubmit();
  await vi.waitFor(() => expect(api.post).toHaveBeenCalledWith('/projects/OXI/issues', expect.objectContaining({ summary: 'Offline', description: 'Plain *words*' })));
});

it('empties the plain field for another issue', async () => {
  write('About the first');
  const summary = /** @type {HTMLInputElement} */ (document.querySelector('dialog[open] .summary input'));
  summary.value = 'First';
  summary.dispatchEvent(new Event('input', { bubbles: true }));
  /** @type {HTMLInputElement} */ (document.querySelector('dialog[open] .another input')).click();
  flushSync();
  document.querySelector('form')?.requestSubmit();
  await vi.waitFor(() => (flushSync(), expect(summary.value).toBe('')));
  expect(editor()).toBeNull();
  expect(area().value).toBe('');
});

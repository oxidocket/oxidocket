// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// What comes after the first screen: the dialog for a new issue, with the
// editor, and the Markdown of an announcement.
import { createRawSnippet, flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { modelModals } from '../components/__fixtures__/modal.js';
import { fakeLayout } from '../editor/testing.js';
vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(async () => []), list: vi.fn(async () => []), post: vi.fn(), put: vi.fn() } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { instance } = await import('../state/instance.svelte.js');
const { openCreateIssue } = await import('../state/issueUi.svelte.js');
const { projects } = await import('../state/projects.svelte.js');
const { session } = await import('../state/session.svelte.js');
const { default: InstanceBanner } = await import('../components/InstanceBanner.svelte');
const { default: AppShell } = await import('./AppShell.svelte');

let app;
beforeEach(() => {
  modelModals();
  fakeLayout();
  window.matchMedia ??= () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
  Object.assign(session, { status: 'authed', user: { id: 'u1', username: 'ada', display_name: 'Ada' } });
  Object.assign(projects, { status: 'ready', items: [{ id: 'p', key: 'OXI', name: 'Oxi', my_role: 'member', is_archived: false, tickets_enabled: true }] });
});
afterEach(async () => {
  await unmount(app);
  document.body.replaceChildren();
});

it('the dialog for a new issue opens when it is asked for before it is loaded', async () => {
  app = mount(AppShell, { target: document.body, props: { children: createRawSnippet(() => ({ render: () => '<p>Screen</p>' })) } });
  flushSync();
  const shortcut = vi.fn();
  addEventListener('keydown', shortcut);
  openCreateIssue({ summary: 'Written before' });
  flushSync();
  // Letters typed ahead are no shortcuts.
  document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'g', bubbles: true, cancelable: true }));
  expect(shortcut).not.toHaveBeenCalled();
  removeEventListener('keydown', shortcut);
  await vi.waitFor(() => (flushSync(), expect(document.querySelector('dialog[open] input')?.value).toBe('Written before')), { timeout: 5000 });
});

it('an announcement shows its Markdown, and follows it', async () => {
  const props = $state({ banner: { message: 'Down **tonight**', severity: 'info' } });
  app = mount(InstanceBanner, { target: document.body, props });
  await vi.waitFor(() => (flushSync(), expect(document.querySelector('.msg strong')?.textContent).toBe('tonight')));
  props.banner = { message: 'Up *again*', severity: 'info' };
  flushSync();
  expect(document.querySelector('.msg em').textContent).toBe('again');
});

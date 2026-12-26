// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The list of spaces: what is yours, what others share with you, and leaving one.
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(async () => ({ items: [], next_cursor: null })), list: vi.fn(), delete: vi.fn() } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { api } = await import('../lib/api.js');
const { answerConfirm, confirmState } = await import('../state/confirm.svelte.js');
const { instance } = await import('../state/instance.svelte.js');
const { session } = await import('../state/session.svelte.js');
const { resetSpaces } = await import('../state/spaces.svelte.js');
const { default: Spaces } = await import('./Spaces.svelte');

const of = (name) => ({ id: name, name, owner: { id: `o-${name}`, username: name }, visibility: 'private', my_role: 'viewer', shared_with_me: true, read_only: null, access_expires_at: null });
let shared;
let component;
beforeEach(() => {
  resetSpaces();
  session.user = { id: 'a', username: 'ada', display_name: 'Ada' };
  shared = [of('grace'), of('linus')];
  api.list.mockImplementation(async () => [...shared]);
  api.delete.mockImplementation(async (path) => void (shared = shared.filter((s) => !path.includes(`/${s.id}/`))));
});
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
  instance.personal_spaces_enabled = true;
});

it('keeps the place of the keyboard after leaving a space', async () => {
  component = mount(Spaces, { target: document.body });
  for (const left of [1, 0]) {
    await vi.waitFor(() => (flushSync(), expect(document.querySelectorAll('.leave')).toHaveLength(left + 1)));
    const button = document.querySelector('.leave');
    button.focus();
    button.click();
    await vi.waitFor(() => expect(confirmState.request).not.toBeNull());
    answerConfirm(true);
    await vi.waitFor(() => (flushSync(), expect(document.querySelectorAll('.leave')).toHaveLength(left)));
    await vi.waitFor(() => expect(document.activeElement?.textContent).toBe('Shared with you'));
  }
  expect(document.body.textContent).toContain('When someone shares their space with you');
});

it('leads you to the export of your space while spaces are switched off', async () => {
  instance.personal_spaces_enabled = false;
  shared = [{ ...of('ada'), owner: session.user, read_only: 'switched_off', shared_with_me: false }];
  component = mount(Spaces, { target: document.body });
  await vi.waitFor(() => (flushSync(), expect(document.querySelector('a[href="/u/ada?view=settings"]')?.textContent.trim()).toBe('Export')));
});

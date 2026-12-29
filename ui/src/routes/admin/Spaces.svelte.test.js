// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Administrators open a space with a reason, and give away what someone left.
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(async () => []), post: vi.fn() } }));
vi.mock('../../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));
vi.mock('../../state/nav.svelte.js', async (original) => ({ ...(await original()), navigate: vi.fn() }));

const { api, ApiError } = await import('../../lib/api.js');
const { instance } = await import('../../state/instance.svelte.js');
const { navigate } = await import('../../state/nav.svelte.js');
const { default: Spaces } = await import('./Spaces.svelte');

const grace = { id: 'g', username: 'grace', display_name: 'Grace Hopper' };
const listed = (more = {}) => ({ id: 's1', name: 'grace', owner: grace, owner_is_active: true, owner_deactivated_at: null, can_reassign: false, my_role: null, access_expires_at: null, created_at: '2026-01-01T00:00:00Z', ...more });
let component;
beforeEach(() => {
  HTMLDialogElement.prototype.showModal ??= function () { this.open = true; };
  HTMLDialogElement.prototype.close ??= function () { this.open = false; };
  instance.personal_spaces_enabled = true;
});
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
  vi.clearAllMocks();
});
const text = () => (flushSync(), document.body.textContent.replace(/\s+/g, ' '));
const shows = (t) => vi.waitFor(() => expect(text()).toContain(t));
const button = (name) => [...document.querySelectorAll('button')].find((b) => (b.getAttribute('aria-label') ?? b.textContent.trim()) === name);
async function start(...items) {
  api.get.mockResolvedValue({ items, next_cursor: null });
  component = mount(Spaces, { target: document.body, props: { query: {} } });
  await shows('Grace Hopper');
}

it('opens a space for an hour, with a reason that the owner gets', async () => {
  await start(listed());
  expect(button('Give away the personal project of Grace Hopper')).toBeUndefined();
  button('Open the personal project of Grace Hopper').click();
  await shows('Grace Hopper gets a notification');
  button('Open for an hour').click();
  await shows('Write why you need to read it.');
  expect(api.post).not.toHaveBeenCalled();
  const reason = document.querySelector('textarea');
  reason.value = 'x@example.com';
  reason.dispatchEvent(new Event('input', { bubbles: true }));
  api.post.mockRejectedValueOnce(new ApiError(422, { status: 422, errors: { reason: ['must say more than an email address'] } }));
  button('Open for an hour').click();
  await shows('must say more than an email address');
  api.post.mockResolvedValueOnce({ ...listed({ my_role: 'viewer' }), access_expires_at: '2030-01-01T00:00:00Z' });
  button('Open for an hour').click();
  await vi.waitFor(() => expect(navigate).toHaveBeenCalledWith('/u/grace'));
});

it('says when a space can be given away, before one tries', async () => {
  await start(listed({ owner_is_active: false, owner_deactivated_at: '2026-01-01T12:00:00Z' }));
  button('Give away the personal project of Grace Hopper').click();
  await shows('deactivated for 7 days without a break');
  await shows('Jan 8, 2026');
  expect(button('Give it away')).toBeUndefined();
});

it('offers nothing that fails while spaces are switched off', async () => {
  instance.personal_spaces_enabled = false;
  await start(listed(), listed({ id: 's2', name: 'left', owner_is_active: false, can_reassign: true }));
  await shows('Personal projects are switched off.');
  expect(document.querySelectorAll('tbody button')).toHaveLength(0);
});

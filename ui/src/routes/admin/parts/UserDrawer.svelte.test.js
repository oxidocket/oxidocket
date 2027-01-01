// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// An administrator sees which of a person's API tokens have expired.
import { afterEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { modelModals } from '../../../components/__fixtures__/modal.js';

vi.mock('../../../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn() } }));

const { api } = await import('../../../lib/api.js');
const { default: UserDrawer } = await import('./UserDrawer.svelte');

const mia = { id: 'u1', username: 'mia', display_name: 'Mia', email: null, is_admin: false, is_active: true, auth_source: 'local', created_at: '2026-01-01T00:00:00Z' };
const token = (name, days) => ({
  id: name, name, token_prefix: 'odk_x', scopes: ['read'], mcp_grants: [], created_at: '2026-01-01T00:00:00Z', last_used_at: null,
  expires_at: days === null ? null : new Date(Date.now() + days * 864e5).toISOString(),
});

let component;
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
});

/** The API tokens part of the drawer, once it has loaded. */
async function tokensPart(items) {
  modelModals();
  api.get.mockImplementation(async (path) => (path === '/users/u1' ? mia : { items: path.includes('/tokens') ? items : [], next_cursor: null }));
  component = mount(UserDrawer, { target: document.body, props: { id: 'u1', initial: mia, features: { identities: false }, onclose: () => {}, onchanged: () => {} } });
  return vi.waitFor(() => {
    flushSync();
    const part = document.querySelector('[aria-labelledby="ud-tokens"]');
    expect(part.querySelector('li, p')).toBeTruthy();
    return part;
  });
}

it('says which API tokens have expired', async () => {
  const part = await tokensPart([token('forever', null), token('live', 1), token('old', -1)]);
  const lines = [...part.querySelectorAll('li .adm-sub')].map((e) => e.textContent.match(/expire[sd]/)?.[0]);
  expect(lines).toEqual([undefined, 'expires', 'expired']);
});

it('says that there are no API tokens', async () => {
  expect((await tokensPart([])).querySelector('p').textContent).toBe('No API tokens.');
});

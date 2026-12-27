// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Signing on with the sign-on of an organization leads back to the page one was on.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, expect, it, vi } from 'vitest';
vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn() } }));

const { api } = await import('../lib/api.js');
const { nav } = await import('../state/nav.svelte.js');
const { default: Login } = await import('./Login.svelte');

let app;
afterEach(() => unmount(app));

it.each([
  ['/p/k7m2qx9a?view=edit#part-3', '/p/k7m2qx9a?view=edit#part-3'],
  [undefined, '/'],
  ['https://evil.example/', '/'],
])('from %s', async (next, back) => {
  const login_url = 'https://dock.example/api/v1/auth/oidc/7/start';
  api.get.mockImplementation(async (path) => (path === '/auth/providers' ? [{ id: '7', kind: 'oidc', name: 'Acme', login_url }] : {}));
  nav.query = next ? { next } : {};
  app = mount(Login, { target: document.body });
  const link = await vi.waitFor(() => (flushSync(), document.querySelector('.sso a') ?? Promise.reject(new Error('no link'))));
  const to = new URL(link.href);
  expect(to.origin + to.pathname).toBe(login_url);
  expect(to.searchParams.get('return_to')).toBe(back);
});

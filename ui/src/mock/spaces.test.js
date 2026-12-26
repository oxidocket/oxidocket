// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterAll, beforeAll, expect, it, vi } from 'vitest';
import { installMock } from './index.js';

const realFetch = window.fetch;
const call = async (method, path, body) => {
  const res = await window.fetch(`/api/v1${path}`, { method, headers: { 'X-Requested-With': 'oxidocket' }, body: body && JSON.stringify(body) });
  return { status: res.status, body: res.status === 204 ? null : await res.json() };
};
const signOn = (username) => call('POST', '/auth/login', { username, password: 'oxidocket' });

beforeAll(async () => {
  vi.spyOn(console, 'info').mockImplementation(() => {});
  localStorage.clear();
  window.fetch = vi.fn(async () => new Response(null, { status: 404 }));
  await installMock();
  await signOn('ada');
});
afterAll(() => {
  window.fetch = realFetch;
  vi.restoreAllMocks();
});

it('creates a space with pages in it, that others cannot see', async () => {
  expect((await call('GET', '/me/space')).status).toBe(404);
  expect((await call('GET', '/me/space/name?name=grace')).body).toEqual({ available: false });
  expect((await call('POST', '/me/space', { name: 'support' })).body.errors.name).toEqual(['is already taken']);
  const { body: mine } = await call('POST', '/me/space', { name: 'ada' });
  expect(mine).toMatchObject({ name: 'ada', my_role: 'admin', visibility: 'private', read_only: null });
  const { body: page } = await call('POST', `/projects/${mine.id}/pages`, { title: 'Ideas' });
  expect(page).toMatchObject({ project: { kind: 'personal' }, space: { name: 'ada' } });
  expect(page.path).toMatch(/^\/u\/ada\/ideas-/);
  await signOn('ken');
  expect((await call('GET', '/spaces/ada')).status).toBe(404);
  expect((await call('GET', `/pages/${page.id}`)).status).toBe(404);
  await signOn('ada');
});

it('lets administrators in for an hour with a reason, and gives away only what its owner left', async () => {
  await signOn('ken');
  await call('POST', '/me/space', {});
  await signOn('ada');
  const spaceOf = async (name) => (await call('GET', '/admin/spaces')).body.items.find((s) => s.name === name);
  const ken = await spaceOf('ken');
  expect(ken).toMatchObject({ my_role: null, can_reassign: false });
  expect((await call('POST', `/admin/spaces/${ken.id}/access`, { reason: ' ' })).status).toBe(422);
  expect((await call('POST', `/admin/spaces/${ken.id}/access`, { reason: 'a ticket' })).body).toMatchObject({ my_role: 'viewer' });
  expect((await call('POST', `/admin/spaces/${ken.id}/access`, { reason: 'again' })).body.type).toBe('space_open');
  expect((await call('POST', `/admin/spaces/${ken.id}/owner`, { user_id: 'x' })).body.type).toBe('owner_recently_active');
});

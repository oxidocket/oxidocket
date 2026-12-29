// SPDX-License-Identifier: MPL-2.0

import { beforeEach, expect, it, vi } from 'vitest';

let heard;
vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn() } }));
vi.mock('./live.svelte.js', () => ({ live: { subscribe: vi.fn((topics, cb) => ((heard = { topics, cb }), () => (heard = null))) }, liveState: { status: 'live' } }));

const { api, ApiError } = await import('../lib/api.js');
const { forgetPerson } = await import('../lib/forget.js');
const { session } = await import('./session.svelte.js');
const { adoptSpace, followSpaces, loadSpaces, mySpace, resetSpaces, sharedSpaces, spaceMeta, spaces, spaceTitle } = await import('./spaces.svelte.js');

const ada = { id: 'a', username: 'ada', display_name: 'Ada' };
const bob = { id: 'b', username: 'bob', display_name: 'Bob' };
const space = (more = {}) => ({ id: 's1', name: 'ada', owner: ada, visibility: 'private', my_role: 'admin', shared_with_me: false, read_only: null, access_expires_at: null, ...more });
const missing = () => new ApiError(404, { detail: 'no such space' });

beforeEach(() => {
  vi.clearAllMocks();
  resetSpaces();
  session.user = ada;
  heard = null;
});

it('tells your own space from those shared with you', async () => {
  const bobs = space({ id: 's2', name: 'bob', owner: bob, my_role: 'viewer', shared_with_me: true });
  api.list.mockResolvedValue([bobs, space()]);
  await loadSpaces();
  expect(mySpace().id).toBe('s1');
  expect(sharedSpaces().map((s) => s.id)).toEqual(['s2']);
  expect([spaceTitle(mySpace()), spaceTitle(bobs)]).toEqual(['My personal project', 'bob’s personal project']);
});

it('asks anew for the next person, also when the last one left before the answer', async () => {
  // It never comes: lib/api.js.
  api.list.mockReturnValueOnce(new Promise(() => {})).mockResolvedValueOnce([space({ id: 's2', name: 'bob', owner: bob })]);
  loadSpaces();
  forgetPerson();
  expect(spaces.status).toBe('idle');
  await loadSpaces();
  expect(spaces.items.map((s) => s.id)).toEqual(['s2']);
});

it('asks who it is shared with only for the owner', async () => {
  api.get.mockImplementation(async (path) => (path.endsWith('/members') ? [{ user: bob, role: 'member' }] : space()));
  const mine = spaceMeta('ada');
  await mine.load();
  expect(mine.user('b')).toEqual(bob);
  expect([mine.isAdmin, mine.canEdit, mine.key]).toEqual([true, true, 's1']);

  api.get.mockClear();
  api.get.mockResolvedValue(space({ id: 's2', name: 'bob', owner: bob, my_role: 'viewer' }));
  const theirs = spaceMeta('bob');
  await theirs.load();
  expect(api.get).toHaveBeenCalledTimes(1);
  expect([theirs.canEdit, theirs.user('b'), theirs.user('x')]).toEqual([false, bob, null]);
  expect(theirs.readOnly).toContain('not change them');
});

it('says why nobody can change it', async () => {
  api.get.mockResolvedValue(space({ my_role: 'viewer', read_only: 'switched_off' }));
  await spaceMeta('ada').load();
  expect(spaceMeta('ADA').canContribute).toBe(false);
  expect(spaceMeta('ADA').readOnly).toContain('switched off');
});

it('finds a space again that is renamed while it is on the screen', async () => {
  api.get.mockResolvedValue(space({ my_role: 'viewer', owner: bob, name: 'bob' }));
  const meta = spaceMeta('bob');
  const stop = meta.follow();
  await meta.load();
  expect(heard.topics).toContain('project:s1');
  api.get.mockRejectedValue(missing());
  api.list.mockResolvedValue([space({ my_role: 'viewer', owner: bob, name: 'robert' })]);
  heard.cb({ kind: 'project.updated' });
  await vi.waitFor(() => expect(meta.space.name).toBe('robert'));
  // And when it is not shared any more, it is gone.
  api.list.mockResolvedValue([]);
  heard.cb({ kind: 'revoked' });
  await vi.waitFor(() => expect(meta.status).toBe('missing'));
  expect(meta.space).toBeNull();
  stop();
  expect(heard).toBeNull();
});

it('takes a new or changed space into the list at once', () => {
  adoptSpace(space());
  adoptSpace(space({ name: 'lovelace' }));
  expect(spaces.items.map((s) => s.name)).toEqual(['lovelace']);
  expect(spaceMeta('Lovelace').status).toBe('ready');
});

it('knows whom it is shared with also under a new name, and says when it does not know', async () => {
  let fails = true;
  api.get.mockImplementation(async (path) => {
    if (!path.endsWith('/members')) return space({ name: 'countess' });
    if (fails) throw new ApiError(500, { status: 500 });
    return [{ user: bob, role: 'viewer' }];
  });
  adoptSpace(space({ name: 'countess' }));
  const meta = spaceMeta('countess');
  await meta.load();
  expect([meta.status, meta.members, meta.membersKnown]).toEqual(['ready', [], false]);
  fails = false;
  await meta.load();
  expect([meta.members.length, meta.membersKnown]).toEqual([1, true]);
  api.get.mockClear();
  await meta.load();
  expect(api.get).not.toHaveBeenCalled();
});

const events = {
  'a change of it': { kind: 'space.updated', data: { space_id: 's1' } },
  'spaces switched on or off': { kind: 'settings.updated' },
  'events that were missed': { kind: 'resync' },
};
it.each(Object.entries(events))('learns of %s, in the list and on the screen', async (_, event) => {
  api.list.mockResolvedValue([space({ name: 'bob', owner: bob, my_role: 'viewer' })]);
  await loadSpaces();
  const stop = followSpaces('a');
  expect(heard.topics).toEqual(['user:a', 'instance']);
  api.list.mockResolvedValue([space({ name: 'robert', owner: bob, my_role: 'viewer' })]);
  heard.cb(event);
  await vi.waitFor(() => expect(spaces.items[0].name).toBe('robert'));
  stop();

  api.get.mockResolvedValue(space({ my_role: 'member', owner: bob, name: 'bob' }));
  const meta = spaceMeta('bob');
  const leave = meta.follow();
  await meta.load();
  expect(heard.topics).toEqual(['user:a', 'instance', 'project:s1']);
  expect(meta.canEdit).toBe(true);
  api.get.mockResolvedValue(space({ my_role: 'viewer', owner: bob, name: 'bob' }));
  heard.cb(event);
  await vi.waitFor(() => expect(meta.canEdit).toBe(false));
  // Another space is no news for this one.
  api.get.mockClear();
  heard.cb({ kind: 'space.updated', data: { space_id: 's9' } });
  expect(api.get).not.toHaveBeenCalled();
  leave();
});

it('asks again when it changed while the answer was on its way', async () => {
  const first = Promise.withResolvers();
  api.get.mockReturnValueOnce(first.promise).mockResolvedValue(space({ my_role: 'viewer', owner: bob }));
  const meta = spaceMeta('ada');
  const stop = meta.follow();
  const loading = meta.load();
  heard.cb({ kind: 'resync' });
  first.resolve(space({ my_role: 'member', owner: bob }));
  await loading;
  expect(meta.canEdit).toBe(false);
  expect(api.get).toHaveBeenCalledTimes(2);
  stop();
});

it('opens by itself when it is shared with you while you look at its address', async () => {
  api.get.mockRejectedValue(missing());
  const meta = spaceMeta('bob');
  const stop = meta.follow();
  await meta.load();
  expect(meta.status).toBe('missing');
  api.get.mockResolvedValue(space({ my_role: 'viewer', owner: bob, name: 'bob' }));
  heard.cb({ kind: 'space.updated', data: { space_id: 's1' } });
  expect(meta.status).toBe('missing');
  await vi.waitFor(() => expect(meta.status).toBe('ready'));
  expect(heard.topics).toContain('project:s1');
  stop();
});

it('asks again after nobody followed it for a while, and shows what it had until then', async () => {
  api.get.mockResolvedValue(space({ my_role: 'member', owner: bob }));
  const meta = spaceMeta('ada');
  const stop = meta.follow();
  await meta.load();
  await meta.load();
  expect(api.get).toHaveBeenCalledTimes(1);
  stop();
  api.get.mockResolvedValue(space({ my_role: 'viewer', owner: bob }));
  const again = meta.follow();
  const loading = meta.load();
  expect(meta.status).toBe('ready');
  await loading;
  expect(meta.canEdit).toBe(false);
  again();
});

it('keeps saying that the hour is over, whatever else changes', async () => {
  api.get.mockResolvedValue(space({ my_role: 'viewer', owner: bob, access_expires_at: new Date().toISOString() }));
  const meta = spaceMeta('ada');
  const stop = meta.follow();
  await meta.load();
  api.get.mockRejectedValue(missing());
  api.list.mockResolvedValue([]);
  heard.cb({ kind: 'revoked' });
  await vi.waitFor(() => expect(meta.over).toBe(true));
  heard.cb({ kind: 'settings.updated' });
  await meta.load();
  expect(meta.over).toBe(true);
  stop();
});

// SPDX-License-Identifier: MPL-2.0

// A project whose tickets are off: nothing of them is asked for or kept.
import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn() } }));
vi.mock('./live.svelte.js', () => ({ live: { subscribe: vi.fn(() => () => {}) } }));

const { api, ApiError } = await import('../lib/api.js');
const { live } = await import('./live.svelte.js');
const { projectMeta } = await import('./projectMeta.svelte.js');
const { session } = await import('./session.svelte.js');
const { loadProjects, projects } = await import('./projects.svelte.js');

let server;
let asked;
const listed = () => ({ id: 'p1', key: server.key, ...server.project });
let n = 0;
beforeEach(() => {
  asked = [];
  // Metadata is cached per key: each test has its own project.
  server = { key: `K${++n}`, project: { tickets_enabled: true } };
  projects.items = [];
  projects.status = 'ready';
  api.list.mockImplementation(async () => [listed()]);
  api.get.mockImplementation(async (path) => {
    const what = path.split('/')[3] ?? 'project';
    asked.push(what);
    if (what === 'project') return listed();
    if (what === 'members') return [];
    if (!server.project.tickets_enabled) throw new ApiError(404, { type: 'tickets_disabled', status: 404 });
    return { workflow: { statuses: [{ id: 's', position: 0 }], transitions: [], restricted: false }, 'issue-types': [{ id: 't' }], boards: [{ id: 'b' }] }[what];
  });
});

describe('a project without tickets', () => {
  it('is ready, with no workflow, types or boards', async () => {
    server.project.tickets_enabled = false;
    const meta = projectMeta(server.key);
    await meta.load();
    await meta.loadBoards();
    expect(meta).toMatchObject({ status: 'ready', ticketsOn: false, statuses: [], types: [], boards: [] });
  });

  it.each([
    ['the project list', (list, own) => (list(), own())],
    ['the project', (list, own) => (own(), list())],
  ])('is not asked for them while nobody knows, and %s says so first', async (_, answer) => {
    server.project.tickets_enabled = false;
    const [list, own] = [Promise.withResolvers(), Promise.withResolvers()];
    projects.status = 'idle';
    api.list.mockImplementation(() => list.promise);
    const get = api.get.getMockImplementation();
    api.get.mockImplementation((path) => (path.split('/')[3] ? get(path) : own.promise));
    const listing = loadProjects();
    const meta = projectMeta(server.key);
    const done = Promise.all([meta.load(), meta.loadBoards()]);
    expect(meta.isUnsure).toBe(true);
    answer(() => list.resolve([listed()]), () => own.resolve(listed()));
    await Promise.all([done, listing]);
    expect(asked).toEqual(['members']);
    expect(meta).toMatchObject({ isUnsure: false, ticketsOn: false, boards: [] });
  });

  it.each([
    [false, [], []],
    [true, ['boards'], [{ id: 'b' }]],
  ])('waits with the boards until the project list says whether there are any (%s)', async (on, requests, boards) => {
    server.project.tickets_enabled = on;
    const list = Promise.withResolvers();
    projects.status = 'idle';
    api.list.mockImplementation(() => list.promise);
    loadProjects();
    const loading = projectMeta(server.key).loadBoards();
    expect(asked).toEqual([]);
    list.resolve([listed()]);
    expect(await loading).toEqual(boards);
    expect(asked).toEqual(requests);
  });

  it('is not asked for them when the project list already says so', async () => {
    server.project.tickets_enabled = false;
    projects.items = [listed()];
    const meta = projectMeta(server.key);
    await Promise.all([meta.load(), meta.loadBoards()]);
    expect(asked.sort()).toEqual(['members', 'project']);
  });

  it('gets them all when the list was out of date', async () => {
    projects.items = [{ ...listed(), tickets_enabled: false }];
    const meta = projectMeta(server.key);
    await meta.load();
    await meta.loadBoards();
    expect(meta).toMatchObject({ ticketsOn: true, statuses: [{ id: 's' }], types: [{ id: 't' }], boards: [{ id: 'b' }] });
  });

  it('follows the switch live, also in the project list', async () => {
    const meta = projectMeta(server.key);
    await meta.load();
    await meta.loadBoards();
    meta.follow();
    const event = live.subscribe.mock.lastCall[1];
    server.project.tickets_enabled = false;
    event({ kind: 'project.updated' });
    await vi.waitFor(() => expect(meta.types).toEqual([]));
    expect(await meta.loadBoards()).toEqual([]);
    await vi.waitFor(() => expect(projects.items[0].tickets_enabled).toBe(false));
    server.project.tickets_enabled = true;
    event({ kind: 'project.updated' });
    await vi.waitFor(() => expect(meta.types).toEqual([{ id: 't' }]));
    expect(await meta.loadBoards()).toEqual([{ id: 'b' }]);
  });
});

describe('access that ends and comes back', () => {
  it('is followed again, and asked about only while a screen shows it', async () => {
    const focus = new EventTarget();
    vi.stubGlobal('addEventListener', focus.addEventListener.bind(focus));
    vi.stubGlobal('removeEventListener', focus.removeEventListener.bind(focus));
    const stopped = vi.fn();
    live.subscribe.mockReturnValue(stopped);
    const meta = projectMeta(server.key);
    await meta.load();
    const leave = meta.follow();
    const usual = api.get.getMockImplementation();
    const none = async () => {
      throw new ApiError(404, { status: 404 });
    };
    api.get.mockImplementation(none);
    live.subscribe.mockClear();
    await meta.load({ force: true });
    expect(meta).toMatchObject({ status: 'missing', project: null });
    expect(stopped).toHaveBeenCalledTimes(1);
    api.get.mockImplementation(usual);
    focus.dispatchEvent(new Event('focus'));
    await vi.waitFor(() => expect(meta.status).toBe('ready'));
    expect(live.subscribe).toHaveBeenCalledTimes(1);

    api.get.mockImplementation(none);
    await meta.load({ force: true });
    leave();
    api.get.mockClear();
    focus.dispatchEvent(new Event('focus'));
    expect(api.get).not.toHaveBeenCalled();
    live.subscribe.mockReturnValue(() => {});
    vi.unstubAllGlobals();
  });
  // The stream ends with your access: what happens until it is back shows as a gap.
  it.each(['member.added', 'resync'])('is found out when you are told that you are a member again (%s)', async (kind) => {
    const heard = new Map();
    live.subscribe.mockImplementation((topics, cb) => (heard.set(topics.join(), cb), () => heard.delete(topics.join())));
    session.user = { id: 'me' };
    const meta = projectMeta(server.key);
    const leave = meta.follow();
    await meta.load();
    const usual = api.get.getMockImplementation();
    api.get.mockRejectedValue(new ApiError(404, { status: 404 }));
    await meta.load({ force: true });
    expect([meta.status, [...heard.keys()]]).toEqual(['missing', ['user:me']]);
    api.get.mockImplementation(usual);
    heard.get('user:me')({ kind, data: {} });
    await vi.waitFor(() => expect(meta.status).toBe('ready'));
    // While you have it, the topic of the project says all there is to know.
    api.get.mockClear();
    heard.get('user:me')({ kind, data: {} });
    expect(api.get).not.toHaveBeenCalled();
    leave();
    expect(heard.size).toBe(0);
    session.user = null;
    live.subscribe.mockImplementation(() => () => {});
  });
});

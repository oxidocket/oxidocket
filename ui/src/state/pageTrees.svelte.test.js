// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), post: vi.fn(), patch: vi.fn(), delete: vi.fn(), list: vi.fn(async () => []) } }));
vi.mock('./live.svelte.js', () => ({ live: { subscribe: vi.fn(() => () => {}) }, liveState: { status: 'live' } }));

const { api, ApiError } = await import('../lib/api.js');
const { live, liveState } = await import('./live.svelte.js');
const { pageTree } = await import('./pageTrees.svelte.js');
const { projects } = await import('./projects.svelte.js');
const { toasts } = await import('./toasts.svelte.js');
const { treeRows } = await import('../lib/pages/tree.js');

const node = (id, parent_id, rank, title = id.toUpperCase()) => ({ id, short_id: `s${id}`, parent_id, rank, title, slug: id, updated_at: '2026-01-01T00:00:00Z' });
let nodes;
let pages;
let n = 0;
let store;
const shape = () => treeRows(store.tree, new Set(store.nodes.map((x) => x.id))).map((r) => `${'.'.repeat(r.depth - 1)}${r.node.title}`).join(' ');
const event = (kind, data) => live.subscribe.mock.lastCall[1]({ kind, data, receivedAt: Date.now() });

beforeEach(async () => {
  vi.clearAllMocks();
  localStorage.clear();
  toasts.items = [];
  liveState.status = 'live';
  nodes = [node('a', null, '10'), node('a1', 'a', '10'), node('b', null, '20')];
  pages = {};
  api.get.mockImplementation(async (path) => {
    if (path.startsWith('/projects/')) return nodes;
    const page = pages[path.split('/')[2]];
    if (!page) throw new ApiError(404, { status: 404 });
    return page;
  });
  api.post.mockImplementation(async (path) => ({ id: path.split('/')[2] }));
  store = pageTree(`P${++n}`);
  await store.load();
  store.follow('p1');
});

describe('loading', () => {
  it('has the tree, and asks once for several screens', async () => {
    expect(store.status).toBe('ready');
    expect(shape()).toBe('A .A1 B');
    const other = pageTree(`Q${n}`);
    await Promise.all([other.load(), other.load()]);
    expect(api.get).toHaveBeenCalledTimes(2);
    expect(pageTree(`P${n}`)).toBe(store);
  });
  it('asks again when nobody followed it for a while', async () => {
    const other = pageTree(`R${n}`);
    await other.load();
    api.get.mockClear();
    other.follow('p1')();
    expect(api.get).not.toHaveBeenCalled();
    vi.spyOn(Date, 'now').mockReturnValue(Date.now() + 60_000);
    other.follow('p1')();
    vi.restoreAllMocks();
    expect(api.get).toHaveBeenCalledTimes(1);
  });
  it('tells pages switched off from a project that is not there', async () => {
    const failing = async (problem) => {
      api.get.mockRejectedValueOnce(new ApiError(404, { status: 404, ...problem }));
      const t = pageTree(`X${++n}`);
      await t.load();
      return t.status;
    };
    expect(await failing({ type: 'pages_disabled' })).toBe('off');
    expect(await failing({})).toBe('missing');
  });
  it('forgets the pages of a project you may not see any more', async () => {
    api.get.mockRejectedValue(new ApiError(404, { status: 404, type: 'not_found' }));
    event('revoked');
    await vi.waitFor(() => expect(store.status).toBe('missing'));
    expect(store.nodes).toEqual([]);
  });
  it('asks again when that failed, whole or in part, and says so when it keeps failing', async () => {
    vi.useFakeTimers();
    try {
      const works = api.get.getMockImplementation();
      const fails = async () => { throw new ApiError(502, { status: 502 }); };
      nodes = [...nodes, node('c', null, '30')];
      for (const happens of [() => event('resync'), () => event('page.updated', { page_id: 'a', version: 2, fields: ['title'] })]) {
        api.get.mockImplementation(fails);
        happens();
        await vi.advanceTimersByTimeAsync(60_000);
        expect(store).toMatchObject({ stale: true, status: 'ready' });
        api.get.mockImplementation(works);
        await vi.advanceTimersByTimeAsync(60_000);
        expect(store.stale).toBe(false);
        expect(shape()).toBe('A .A1 B C');
      }
    } finally {
      vi.useRealTimers();
    }
  });
  it('takes invisible direction marks out of titles', async () => {
    nodes = [node('a', null, '10', 'pay\u202Efolder')];
    await store.load({ force: true });
    expect(shape()).toBe('payfolder');
  });
});

describe('open branches', () => {
  it('are remembered', () => {
    store.toggle('a', true);
    expect(JSON.parse(localStorage.getItem(`oxidocket.pages.open.P${n}`))).toEqual(['a']);
    store.toggle('a', false);
    expect([...store.expanded]).toEqual([]);
  });
  it('open up to a page', () => {
    store.reveal('a1');
    expect([...store.expanded]).toEqual(['a']);
  });
});

describe('changes by others', () => {
  it('shows a new page where it was put', async () => {
    pages.c = { ...node('c', 'a', undefined, 'Fresh') };
    event('page.created', { page_id: 'c', parent_id: 'a', rank: '05' });
    await vi.waitFor(() => expect(shape()).toBe('A .Fresh .A1 B'));
  });
  it('takes a new title and keeps the place', async () => {
    pages.a = { ...node('a', null, undefined, 'Renamed') };
    event('page.updated', { page_id: 'a', fields: ['title'] });
    await vi.waitFor(() => expect(shape()).toBe('Renamed .A1 B'));
  });
  it('asks once for the tree when many change at once', async () => {
    api.get.mockClear();
    for (const id of ['a', 'a1', 'b', 'x', 'y']) event('page.updated', { page_id: id, fields: ['title'] });
    nodes = [node('b', null, '20', 'Only')];
    await vi.waitFor(() => expect(shape()).toBe('Only'));
    expect(api.get).toHaveBeenCalledTimes(1);
  });
  it('asks again when something changed while it was loading', async () => {
    let answer;
    api.get.mockImplementationOnce(() => new Promise((r) => (answer = r)));
    const loading = store.load({ force: true });
    event('page.deleted', { page_id: 'b' });
    const old = nodes;
    nodes = nodes.filter((x) => x.id !== 'b');
    answer(old);
    await loading;
    await vi.waitFor(() => expect(shape()).toBe('A .A1'));
  });
});

describe('moving', () => {
  it('shows at once, tells the server and offers to undo', async () => {
    const done = store.move('b', { parent: 'a', index: 0 });
    expect(shape()).toBe('A .B .A1');
    expect(await done).toBe(true);
    expect(api.post).toHaveBeenLastCalledWith('/pages/b/move', { parent_id: 'a', before_id: 'a1' });
    expect(toasts.items[0].message).toBe('B moved');
    await toasts.items[0].action.run();
    expect(api.post).toHaveBeenLastCalledWith('/pages/b/move', { parent_id: null, after_id: 'a' });
    expect(shape()).toBe('A .A1 B');
  });
  it('goes back and says why when it was refused', async () => {
    api.post.mockRejectedValueOnce(new ApiError(422, { status: 422, detail: 'too deep' }));
    expect(await store.move('b', { parent: 'a', index: 0 })).toBe(false);
    expect(shape()).toBe('A .A1 B');
    expect(toasts.items[0]).toMatchObject({ tone: 'error' });
  });
  it('sends quick moves one after the other', async () => {
    const order = [];
    api.post.mockImplementation(async (path) => {
      order.push(`start ${path}`);
      await Promise.resolve();
      order.push(`end ${path}`);
      return {};
    });
    await Promise.all([store.move('b', { parent: null, index: 0 }), store.move('a1', { parent: null, index: 0 })]);
    expect(order).toEqual(['start /pages/b/move', 'end /pages/b/move', 'start /pages/a1/move', 'end /pages/a1/move']);
  });
  it('does nothing for the same place', async () => {
    await store.move('b', { parent: null, index: 1 });
    expect(api.post).not.toHaveBeenCalled();
  });
  it('asks for the ranks when no events come', async () => {
    liveState.status = 'reconnecting';
    api.get.mockClear();
    await store.move('b', { parent: null, index: 0 });
    await vi.waitFor(() => expect(api.get).toHaveBeenCalledTimes(1));
  });
});

describe('moving to another project', () => {
  beforeEach(() => (projects.items = [{ key: 'OPS', name: 'Operations', my_role: 'admin' }]));
  it('takes the branch away, and brings it back to its place', async () => {
    await store.moveAway('a', 'OPS', null);
    expect(api.post).toHaveBeenLastCalledWith('/pages/a/move', { project: 'OPS', parent_id: null });
    expect(shape()).toBe('B');
    await toasts.items[0].action.run();
    expect(api.post).toHaveBeenLastCalledWith('/pages/a/move', { project: `P${n}`, parent_id: null, before_id: 'b' });
    await vi.waitFor(() => expect(shape()).toBe('A .A1 B'));
  });
  it('offers no undo to people who could not move it back: that takes an admin of the other project', async () => {
    projects.items = [{ key: 'OPS', name: 'Operations', my_role: 'member' }];
    expect(await store.moveAway('a', 'OPS', null)).toBe(true);
    expect(toasts.items[0].message).toContain('moved to Operations');
    expect(toasts.items[0].action).toBeUndefined();
  });
  it('says who may, when it was forbidden', async () => {
    api.post.mockRejectedValueOnce(new ApiError(403, { status: 403, detail: 'this action requires the Admin role in the project' }));
    const tell = vi.fn();
    expect(await store.moveAway('a', 'OPS', null, tell)).toBe(false);
    expect(tell).toHaveBeenCalledWith(`This takes an admin of P${n} who is also a member of Operations.`);
    expect(shape()).toBe('A .A1 B');
  });
  it('keeps it when it was refused', async () => {
    api.post.mockRejectedValueOnce(new ApiError(404, { status: 404 }));
    expect(await store.moveAway('a', 'OPS', null, vi.fn())).toBe(false);
    expect(shape()).toBe('A .A1 B');
  });
});

describe('renaming', () => {
  it('uses the version the server has, and undoes with the one it saved', async () => {
    pages.b = { ...node('b', null, '20'), version: 4 };
    api.patch.mockImplementation(async (_, body) => ({ ...pages.b, title: body.title, version: body.version + 1 }));
    await store.rename('b', 'Better');
    expect(api.patch).toHaveBeenLastCalledWith('/pages/b', { version: 4, title: 'Better' });
    expect(shape()).toBe('A .A1 Better');
    await toasts.items[0].action.run();
    expect(api.patch).toHaveBeenLastCalledWith('/pages/b', { version: 5, title: 'B' });
    expect(shape()).toBe('A .A1 B');
  });
  it('goes back when it was refused', async () => {
    expect(await store.rename('b', 'Better')).toBe(false); // gone: 404
    expect(shape()).toBe('A .A1 B');
  });
});

describe('a change that is refused takes back only itself', () => {
  /** The write waits; meanwhile `b` is renamed by someone else, then the write is refused. The server answers with what it has. */
  async function refused(run, method, meanwhile) {
    let refuse;
    api[method].mockImplementationOnce(() => new Promise((_, no) => (refuse = no)));
    const done = run();
    await vi.waitFor(() => expect(refuse).toBeTruthy());
    event('page.updated', { page_id: 'b', version: 2, title: 'Beta', slug: 'beta', fields: ['title', 'slug'] });
    pages.b = { ...node('b', null, '20', 'Beta'), version: 2 };
    await vi.waitFor(() => expect(store.tree.byId.get('b').title).toBe('Beta'));
    meanwhile?.();
    // What is asked for after it has no answer yet: this is what the tree does by itself.
    api.get.mockImplementation(() => new Promise(() => {}));
    refuse(new ApiError(403, { status: 403 }));
    expect(await done).toBe(false);
  }
  it('moving to trash', async () => {
    await refused(() => store.trash('a'), 'delete');
    expect(shape()).toBe('A .A1 Beta');
    expect(api.get).toHaveBeenLastCalledWith(`/projects/${store.ref}/pages`);
  });
  it('moving', async () => {
    await refused(() => store.move('a1', { parent: null, index: 2 }), 'post');
    expect(shape()).toBe('A .A1 Beta');
  });
  it('a move by someone else stays', async () => {
    await refused(() => store.move('a1', { parent: null, index: 2 }), 'post', () => event('page.moved', { page_id: 'a1', parent_id: 'b', rank: '5', fields: ['rank'] }));
    expect(store.tree.byId.get('a1').parent_id).toBe('b');
  });
  it('renaming', async () => {
    pages.a = { ...node('a', null, '10'), version: 1 };
    await refused(() => store.rename('a', 'Mine'), 'patch');
    expect(shape()).toBe('A .A1 Beta');
  });
  it('a name that someone else gave stays', async () => {
    pages.b = { ...node('b', null, '20'), version: 1 };
    await refused(() => store.rename('b', 'Mine'), 'patch');
    expect(shape()).toBe('A .A1 Beta');
  });
});
describe('the trash', () => {
  it('takes a page with all below it, and gives it back', async () => {
    api.delete.mockResolvedValue(null);
    await store.trash('a');
    expect(shape()).toBe('B');
    expect(toasts.items[0].message).toBe('A moved to trash. The page below it went along.');
    await toasts.items[0].action.run();
    expect(api.post).toHaveBeenLastCalledWith('/pages/a/restore');
    await vi.waitFor(() => expect(shape()).toBe('A .A1 B'));
  });
});

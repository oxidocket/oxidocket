// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn() } }));
vi.mock('./nav.svelte.js', () => ({ correctAddress: vi.fn() }));

const { api, ApiError } = await import('../lib/api.js');
const { correctAddress } = await import('./nav.svelte.js');
const { OpenPage } = await import('./openPage.svelte.js');

const PATH = '/projects/OXI/pages/guides/install-k7m2qx9a';
const page = (more) => ({ id: 'p', short_id: 'k7m2qx9a', title: 'Install', slug: 'install', body: 'text', version: 1, path: PATH, project: { id: 'proj' }, ancestors: [{ id: 'up', title: 'Guides' }], deleted_at: null, ...more });
const missing = (type) => new ApiError(404, { status: 404, type });
let open;
let answer;
const event = (kind, data) => open.receive({ kind, data: { actor_id: 'ada', ...data } });

beforeEach(async () => {
  vi.clearAllMocks();
  answer = page();
  api.get.mockImplementation(async () => {
    if (answer instanceof Error) throw answer;
    return answer;
  });
  history.replaceState(null, '', PATH);
  open = new OpenPage();
  await open.load(PATH);
});

describe('asking again whether it is back', () => {
  it('leaves a page alone that is there', async () => {
    api.get.mockClear();
    await open.recheck(PATH);
    expect(api.get).not.toHaveBeenCalled();
  });
  it('shows one that went away as soon as it is', async () => {
    answer = missing();
    await open.refresh();
    expect(open.status).toBe('noaccess');
    await open.recheck(PATH);
    expect(open.status).toBe('noaccess');
    answer = page();
    await open.recheck(PATH);
    expect(open).toMatchObject({ status: 'ready', page: { title: 'Install' } });
  });
});

describe('opening', () => {
  it('asks the server where the address leads', () => {
    expect(api.get).toHaveBeenCalledWith(`/pages/resolve?path=${encodeURIComponent(PATH)}`);
    expect(open).toMatchObject({ status: 'ready', page: { title: 'Install' } });
    expect(correctAddress).not.toHaveBeenCalled();
  });
  it('corrects an old or permanent address', async () => {
    history.replaceState(null, '', '/p/k7m2qx9a');
    open = new OpenPage();
    await open.load('/p/k7m2qx9a');
    expect(correctAddress).toHaveBeenCalledWith(PATH);
  });
  it('does not ask again for the page it shows', async () => {
    api.get.mockClear();
    await open.load(PATH);
    expect(api.get).not.toHaveBeenCalled();
  });
  it('shows the last one asked for, whichever answers first', async () => {
    let slow;
    api.get.mockImplementationOnce(() => new Promise((r) => (slow = r))).mockResolvedValueOnce(page({ id: 'q', title: 'Second' }));
    const first = open.load('/p/aaaaaaa2');
    await open.load('/p/bbbbbbb2');
    slow(page({ id: 'r', title: 'First' }));
    await first;
    expect(open.page.title).toBe('Second');
  });
  it.each([[undefined, 'missing'], ['pages_disabled', 'off']])('a 404 (%s) is %s', async (type, status) => {
    answer = missing(type);
    await open.load('/p/zzzzzzz2');
    expect(open).toMatchObject({ status, page: null });
  });
  it('says what went wrong otherwise', async () => {
    answer = new ApiError(500, { status: 500, detail: 'broken' });
    await open.load('/p/zzzzzzz2');
    expect(open.status).toBe('error');
  });
});

describe('while it is open', () => {
  it('follows a change to the text, and only to newer ones', async () => {
    answer = page({ version: 2, body: 'new' });
    await event('page.updated', { page_id: 'p', version: 2, fields: ['body'] });
    expect(open.page.body).toBe('new');
    api.get.mockClear();
    await event('page.updated', { page_id: 'p', version: 2, fields: ['body'] });
    expect(api.get).not.toHaveBeenCalled();
  });
  it('follows its address when it, or a page above it, is moved or renamed', async () => {
    answer = page({ path: '/projects/OXI/pages/handbook/install-k7m2qx9a' });
    await event('page.updated', { page_id: 'up', version: 2, fields: ['title', 'slug'] });
    expect(correctAddress).toHaveBeenLastCalledWith(answer.path);
    answer = page({ path: '/projects/OPS/pages/install-k7m2qx9a' });
    await event('page.moved', { page_id: 'p', fields: ['project'] });
    expect(correctAddress).toHaveBeenLastCalledWith(answer.path);
  });
  it('ignores other pages', async () => {
    api.get.mockClear();
    await event('page.updated', { page_id: 'other', version: 9, fields: ['title'] });
    await event('page.deleted', { page_id: 'other' });
    expect(api.get).not.toHaveBeenCalled();
  });
  it('stays, as a page in the trash, for those who can restore it', async () => {
    answer = page({ deleted_at: '2026-01-01T00:00:00Z' });
    await event('page.deleted', { page_id: 'up', pages: 2, permanent: false });
    expect(open).toMatchObject({ status: 'ready', by: 'ada' });
    expect(open.page.deleted_at).toBeTruthy();
  });
  it('is gone, and says why, for everyone else', async () => {
    answer = missing();
    await event('page.deleted', { page_id: 'p', permanent: false });
    expect(open).toMatchObject({ status: 'deleted', by: 'ada', page: null });
  });
  it('is gone when it moved out of sight or access ended', async () => {
    answer = missing();
    await open.receive({ kind: 'revoked' });
    expect(open.status).toBe('noaccess');
  });
  it('stays when the connection fails for a moment', async () => {
    answer = new ApiError(502, { status: 502 });
    await open.receive({ kind: 'resync' });
    expect(open).toMatchObject({ status: 'ready', page: { title: 'Install' }, stale: false });
  });
  describe('when asking for the latest fails', () => {
    beforeEach(() => void vi.useFakeTimers());
    afterEach(() => void vi.useRealTimers());
    it('asks again by itself, and shows the change after all', async () => {
      answer = new ApiError(502, { status: 502 });
      await open.receive({ kind: 'resync' });
      answer = page({ version: 2, body: 'newer' });
      await vi.advanceTimersByTimeAsync(5000);
      expect(open).toMatchObject({ stale: false, page: { body: 'newer' } });
    });
    it('says that it may be out of date when that keeps failing, until it works', async () => {
      answer = new ApiError(502, { status: 502 });
      await open.receive({ kind: 'resync' });
      await vi.advanceTimersByTimeAsync(60_000);
      expect(open).toMatchObject({ stale: true, status: 'ready' });
      answer = page({ version: 2 });
      await vi.advanceTimersByTimeAsync(60_000);
      expect(open).toMatchObject({ stale: false, page: { version: 2 } });
    });
    it('remembers that it was deleted, when it finds out only later', async () => {
      answer = new ApiError(502, { status: 502 });
      await event('page.deleted', { page_id: 'p' });
      answer = missing();
      await vi.advanceTimersByTimeAsync(5000);
      expect(open).toMatchObject({ status: 'deleted', by: 'ada' });
    });
    it('no longer asks once nobody looks at it, or at another page', async () => {
      for (const go of [() => open.stop(), () => open.load('/p/aaaaaaa2')]) {
        answer = new ApiError(502, { status: 502 });
        open.adopt(page());
        await open.receive({ kind: 'resync' });
        await go();
        api.get.mockClear();
        await vi.advanceTimersByTimeAsync(60_000);
        expect(api.get).not.toHaveBeenCalled();
      }
    });
  });
  it('goes back to a name it had before without loading it again', async () => {
    api.get.mockClear();
    history.replaceState(null, '', '/projects/OXI/pages/old-name-k7m2qx9a');
    await open.load('/projects/OXI/pages/old-name-k7m2qx9a');
    expect(api.get).not.toHaveBeenCalled();
    expect(correctAddress).toHaveBeenLastCalledWith(PATH);
  });
  describe('an answer to a save of mine that comes late', () => {
    const mine = page({ version: 2, body: 'mine' });
    const theirs = page({ version: 3, body: 'theirs' });
    const held = () => {
      let give;
      api.get.mockImplementationOnce(() => new Promise((r) => (give = r)));
      return (p) => (give(p), new Promise((r) => setTimeout(r)));
    };
    it('does not replace a newer page that is shown', async () => {
      answer = theirs;
      await event('page.updated', { page_id: 'p', version: 3, fields: ['body'] });
      open.adopt(mine);
      expect(open.page).toMatchObject({ version: 3, body: 'theirs' });
    });
    it('nor stops one that is on its way', async () => {
      const give = held();
      event('page.updated', { page_id: 'p', version: 3, fields: ['body'] });
      open.adopt(mine);
      expect(open.page.body).toBe('mine');
      await give(theirs);
      expect(open.page).toMatchObject({ version: 3, body: 'theirs' });
    });
    it('is not replaced by what was asked for before it', async () => {
      const give = held();
      event('page.moved', { page_id: 'p' });
      open.adopt(mine);
      await give(page());
      expect(open.page.body).toBe('mine');
    });
    it('does not take back a move, which keeps the version', async () => {
      const there = '/projects/OXI/pages/install-k7m2qx9a';
      answer = page({ version: 2, body: 'mine', path: there, ancestors: [] });
      await event('page.moved', { page_id: 'p' });
      open.adopt(mine);
      expect(open.page).toMatchObject({ version: 2, path: there, ancestors: [] });
      // The way back is a move as well, and has the same version.
      answer = mine;
      await event('page.moved', { page_id: 'p' });
      expect(open.page.path).toBe(PATH);
    });
    it('another page takes its place whatever its version', async () => {
      open.adopt(page({ id: 'q', version: 1, title: 'New' }));
      expect(open.page.title).toBe('New');
    });
  });
  it('takes a page the screen just saved', () => {
    open.adopt(page({ version: 5, path: '/projects/OXI/pages/guides/setup-k7m2qx9a', title: 'pay\u202Efolder' }));
    expect(open.page).toMatchObject({ version: 5, title: 'payfolder' });
    expect(correctAddress).toHaveBeenCalledWith('/projects/OXI/pages/guides/setup-k7m2qx9a');
  });
});

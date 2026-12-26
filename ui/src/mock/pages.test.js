// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest';
import { installMock } from './index.js';

const realFetch = window.fetch;
const call = async (method, path, body) => {
  const res = await window.fetch(`/api/v1${path}`, { method, headers: { 'X-Requested-With': 'oxidocket' }, body: body && JSON.stringify(body) });
  return { status: res.status, body: res.status === 204 ? null : await res.json() };
};
const ok = async (...args) => {
  const { status, body } = await call(...args);
  expect(status, JSON.stringify(body)).toBeLessThan(300);
  return body;
};
const create = (title, more = {}) => ok('POST', '/projects/DOCS/pages', { title, body: 'one', ...more });
const titlesBelow = async (parent, project = 'DOCS') =>
  (await ok('GET', `/projects/${project}/pages`)).filter((n) => n.parent_id === parent).sort((a, b) => (a.rank < b.rank ? -1 : 1)).map((n) => n.title);

beforeAll(async () => {
  vi.spyOn(console, 'info').mockImplementation(() => {});
  localStorage.clear();
  window.fetch = vi.fn(async () => new Response(null, { status: 404 }));
  await installMock();
  await call('POST', '/auth/login', { username: 'ada', password: 'oxidocket' });
});
afterAll(() => {
  window.fetch = realFetch;
  vi.restoreAllMocks();
});

describe('the pages of the mock API', () => {
  it('says who belongs to a project, which its screens need first', async () => {
    expect((await ok('GET', '/projects/DOCS/members')).find((m) => m.user.username === 'ada')).toMatchObject({ role: 'admin' });
    expect((await call('GET', '/projects/NONE/members')).status).toBe(404);
  });

  it('answers for the tickets of a project as the server does: hidden while they are off', async () => {
    for (const what of ['workflow', 'issue-types', 'boards']) {
      expect(await call('GET', `/projects/DOCS/${what}`)).toMatchObject({ status: 404, body: { type: 'tickets_disabled' } });
      expect((await call('GET', `/projects/PAY/${what}`)).status).toBe(200);
    }
  });

  it('has pages to look at, without their text in the tree', async () => {
    const nodes = await ok('GET', '/projects/DOCS/pages');
    expect(nodes.length).toBeGreaterThan(4);
    expect(Object.keys(nodes[0]).sort()).toEqual(['id', 'parent_id', 'rank', 'short_id', 'slug', 'title', 'updated_at']);
  });

  it('finds a page by an old address and answers with the current one', async () => {
    const page = await create('First name');
    const renamed = await ok('PATCH', `/pages/${page.id}`, { version: 1, title: 'Second name' });
    expect(renamed.path).toBe(`/projects/DOCS/pages/second-name-${page.short_id}`);
    for (const path of [page.path, `/p/${page.short_id}`]) expect((await ok('GET', `/pages/resolve?path=${encodeURIComponent(path)}`)).path).toBe(renamed.path);
    expect((await call('GET', '/pages/resolve?path=/p/zzzzzzz2')).status).toBe(404);
  });

  it('refuses a change to an old version, with the page as it is now', async () => {
    const page = await create('Clash');
    await ok('PATCH', `/pages/${page.id}`, { version: 1, body: 'two' });
    expect(await call('PATCH', `/pages/${page.id}`, { version: 1, body: 'three' })).toMatchObject({ status: 409, body: { type: 'conflict', current: { version: 2, body: 'two' } } });
  });

  it('keeps every version and restores one as a new one', async () => {
    const page = await create('Versions');
    await ok('PATCH', `/pages/${page.id}`, { version: 1, body: 'two' });
    expect(await ok('POST', `/pages/${page.id}/versions/1/restore`)).toMatchObject({ version: 3, body: 'one' });
    const { items } = await ok('GET', `/pages/${page.id}/versions?limit=50`);
    expect(items.map((v) => v.version)).toEqual([3, 2, 1]);
    expect(items[0]).not.toHaveProperty('body');
    expect((await ok('GET', `/pages/${page.id}/versions/2`)).body).toBe('two');
  });

  it('puts pages where they are asked to go', async () => {
    const top = await create('Places');
    const [a, b, c] = [await create('A', { parent_id: top.id }), await create('B', { parent_id: top.id }), await create('C', { parent_id: top.id })];
    await ok('POST', `/pages/${c.id}/move`, { parent_id: top.id, before_id: a.id });
    expect(await titlesBelow(top.id)).toEqual(['C', 'A', 'B']);
    await ok('POST', `/pages/${c.id}/move`, { parent_id: top.id, after_id: a.id });
    expect(await titlesBelow(top.id)).toEqual(['A', 'C', 'B']);
    expect((await ok('POST', `/pages/${c.id}/move`, { parent_id: b.id })).ancestors.map((x) => x.title)).toEqual(['Places', 'B']);
    expect((await call('POST', `/pages/${top.id}/move`, { parent_id: c.id })).body.errors).toHaveProperty('parent_id');
  });

  it('moves a page with everything below it to another project', async () => {
    const top = await create('Travels');
    const below = await create('Luggage', { parent_id: top.id });
    await ok('POST', `/pages/${top.id}/move`, { project: 'PAY', parent_id: null });
    expect((await ok('GET', `/pages/${below.id}`)).path).toMatch(/^\/projects\/PAY\/pages\/travels\/luggage-/);
  });

  it('lets only admins of its project move a page to another one', async () => {
    const top = await create('One way');
    await ok('POST', `/pages/${top.id}/move`, { project: 'PAY', parent_id: null });
    expect((await call('POST', `/pages/${top.id}/move`, { project: 'DOCS', parent_id: null })).status).toBe(403);
  });

  it('trashes, restores and deletes for good', async () => {
    const top = await create('Old');
    const below = await create('Older', { parent_id: top.id });
    await ok('DELETE', `/pages/${top.id}`);
    expect(await titlesBelow(null)).not.toContain('Old');
    expect((await ok('GET', '/projects/DOCS/pages/trash')).items[0]).toMatchObject({ title: 'Old', pages: 2, deleted_by: { username: 'ada' } });
    expect((await ok('GET', `/pages/${below.id}`)).deleted_at).not.toBeNull();
    await ok('POST', `/pages/${top.id}/restore`);
    expect(await titlesBelow(top.id)).toEqual(['Older']);
    await ok('DELETE', `/pages/${top.id}`);
    await ok('DELETE', `/pages/${top.id}?permanent=true`);
    expect((await call('GET', `/pages/${below.id}`)).status).toBe(404);
  });

  it('finds pages, what mentions them and what was viewed', async () => {
    const target = await create('Turbine hall');
    const source = await create('Manual', { body: `See [it](/p/${target.short_id}) and PAY-7 about oil.` });
    expect((await ok('GET', `/pages/${target.id}/backlinks`)).items).toMatchObject([{ kind: 'page', page: { title: 'Manual', path: source.path } }]);
    expect((await ok('GET', '/issues/PAY-7/pages')).items.map((p) => p.id)).toEqual([source.id]);
    expect((await ok('GET', '/issues/PAY-77/pages')).items).toEqual([]);
    expect((await ok('GET', `/references?issues=PAY-7&pages=${target.short_id},zzzzzzzz`)).pages.map((p) => p.id)).toEqual([target.id]);
    expect((await ok('GET', '/search?kinds=pages&q=turbine')).pages).toMatchObject([{ matched: 'title', snippet: null, page: { id: target.id } }]);
    expect((await ok('GET', '/search?kinds=pages&q=manual%20oil')).pages[0]).toMatchObject({ matched: 'body', snippet: expect.stringContaining('about oil') });
    expect((await ok('GET', '/search?kinds=pages&q=anual%20oil')).pages).toEqual([]);
    expect((await ok('GET', '/search?q=turbine')).pages).toEqual([]);
    for (const page of [source, target]) await ok('POST', '/search/recent', { page: page.short_id });
    expect(await ok('GET', '/search/recent')).toMatchObject({ items: [], pages: [{ id: target.id }, { id: source.id }], order: [target.id, source.id] });
    expect((await call('POST', '/search/recent', {})).status).toBe(422);
  });

  it('lets viewers read only, and hides pages that are switched off', async () => {
    expect((await call('POST', '/projects/MOB/pages', { title: 'No' })).status).toBe(403);
    const page = await create('Hidden');
    await ok('PATCH', '/projects/DOCS', { tickets_enabled: true, pages_enabled: false });
    expect(await call('GET', `/pages/${page.id}`)).toMatchObject({ status: 404, body: { type: 'pages_disabled' } });
    await ok('PATCH', '/projects/DOCS', { tickets_enabled: false, pages_enabled: true });
  });

  it('tells everyone what happened, never the title', async () => {
    const abort = new AbortController();
    const res = await window.fetch('/api/v1/events/stream', { signal: abort.signal });
    const seen = [];
    res.body.pipeThrough(new TextDecoderStream()).pipeTo(new WritableStream({ write: (chunk) => void seen.push(chunk) })).catch(() => {});
    const page = await create('Quiet please');
    await vi.waitFor(() => expect(seen.join('')).toContain('page.created'));
    const event = JSON.parse(/event: page\.created\ndata: (.*)/.exec(seen.join(''))[1]);
    expect(event).toMatchObject({ topic: `project:${page.project.id}`, data: { page_id: page.id, project_id: page.project.id, version: 1 } });
    expect(seen.join('')).not.toContain('Quiet');
    abort.abort();
  });
});

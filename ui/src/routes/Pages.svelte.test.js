// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// What the page screens say when there is no page to show.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(), post: vi.fn(), patch: vi.fn(), delete: vi.fn() } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { fakeLayout } = await import('../editor/testing.js');
const { api, ApiError } = await import('../lib/api.js');
const { crumbsFor, documentTitle, titleSettled } = await import('../shell/crumbs.js');
const { nav, page: shellPage } = await import('../state/nav.svelte.js');
const { default: Pages } = await import('./Pages.svelte');
const { default: Project } = await import('./Project.svelte');

let project;
let nodes;
let resolve;
let component;
let n = 0;
beforeEach(() => {
  fakeLayout();
  localStorage.clear();
  project = { id: 'p', key: `R${++n}`, name: 'Handbook', description: '', visibility: 'internal', is_archived: false, my_role: 'member', tickets_enabled: true, pages_enabled: true };
  nodes = [];
  resolve = async () => { throw new ApiError(404, { type: 'not_found', status: 404, detail: 'page not found' }); };
  Object.assign(shellPage, { title: '', project: '', projectKey: '', missing: false });
  api.list.mockImplementation(async () => [{ ...project }]);
  api.get.mockImplementation(async (path) => {
    if (path.startsWith('/pages/resolve')) return resolve();
    if (/^\/projects\/\w+$/.test(path)) return { ...project };
    if (path.endsWith('/pages')) return nodes;
    if (path.endsWith('/workflow')) return { statuses: [], transitions: [], restricted: false };
    return [];
  });
});
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
});
function open(screen, name, path, params, query = {}) {
  history.replaceState(null, '', path);
  Object.assign(nav, { route: { name }, path, params, query });
  component = mount(screen, { target: document.body, props: { params, query } });
}
const outline = (query) => open(Pages, 'page', `/projects/${project.key}/pages`, { key: project.key }, query);
const shows = (text) => vi.waitFor(() => (flushSync(), expect(document.body.textContent).toContain(text)));
const said = () => ({ text: document.body.textContent.trim().replace(/\s+/g, ' '), settled: titleSettled(nav, shellPage), title: documentTitle(crumbsFor(nav, shellPage)) });

describe('a page that is not for you', () => {
  // The server answers all of them alike; the screen must not add a difference.
  it('looks the same by its permanent link and by a path that names the project', async () => {
    open(Pages, 'page', '/p/abcdefg2', { id: 'abcdefg2' });
    await shows('This page isn’t here');
    const missing = said();
    expect(missing).toMatchObject({ settled: true, title: 'Not found – OxiDocket' });
    unmount(component);
    document.body.innerHTML = '';
    open(Pages, 'page', `/projects/${project.key}/pages/secret-plan-abcdefg3`, { key: project.key, path: 'secret-plan-abcdefg3' });
    await shows('This page isn’t here');
    expect(said()).toEqual(missing);
    expect(document.body.textContent).not.toMatch(/secret|Handbook/i);
  });
  it('is not mixed up with a server in trouble', async () => {
    resolve = async () => { throw new ApiError(500, { status: 500, detail: 'try later' }); };
    open(Pages, 'page', '/p/abcdefg2', { id: 'abcdefg2' });
    await shows('This page didn’t load');
    await shows('Try again');
  });
});

describe('the outline', () => {
  it('invites members to write the first page', async () => {
    outline();
    await shows('Write your first page');
    await shows('New page');
  });
  it('offers viewers nothing to write, also by address', async () => {
    project.my_role = 'viewer';
    for (const query of [{}, { view: 'new' }, { view: 'trash' }]) {
      outline(query);
      await shows('Handbook');
      await vi.waitFor(() => (flushSync(), expect(document.querySelector('[aria-busy=true]')).toBeNull()));
      expect(document.body.textContent).not.toContain('New page');
      expect(document.querySelector('textarea')).toBeNull();
      unmount(component);
      document.body.innerHTML = '';
    }
    outline();
  });
  it('says when pages are off', async () => {
    project.pages_enabled = false;
    outline();
    await shows('Pages are off in Handbook');
  });
});

it('a project without tickets opens on its pages, without a step back in between', async () => {
  project.tickets_enabled = false;
  const steps = history.length;
  open(Project, 'project', `/projects/${project.key}`, { key: project.key });
  await vi.waitFor(() => (flushSync(), expect(location.pathname).toBe(`/projects/${project.key}/pages`)));
  expect(history.length).toBe(steps);
});

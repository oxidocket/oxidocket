// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), patch: vi.fn() } }));

const { api } = await import('../lib/api.js');
const { issueUi } = await import('../state/issueUi.svelte.js');
const { OpenPage } = await import('../state/openPage.svelte.js');
const { projects } = await import('../state/projects.svelte.js');
const { contextCommands } = await import('../state/registry.svelte.js');
const { toasts } = await import('../state/toasts.svelte.js');
const { default: TicketFromText } = await import('./TicketFromText.svelte');

const page = { id: 'x', short_id: 'x2345678', slug: 'install', version: 3, title: 'In*stall', body: 'Restart the server. Then wait.', path: '/p/x2345678', project: { id: 'p', key: 'OPS', name: 'Operations' }, space: null, ancestors: [] };
let root;
let app;
let open;
beforeEach(() => {
  history.replaceState(null, '', page.path);
  Range.prototype.getClientRects = () => /** @type {any} */ ([new DOMRect(0, 0, 10, 10)]);
  projects.items = [{ id: 'p', key: 'OPS', my_role: 'member', tickets_enabled: true }, { id: 'q', key: 'Q', my_role: 'viewer', tickets_enabled: true }];
  issueUi.create = null;
  open = new OpenPage();
  open.adopt(page);
  api.patch.mockImplementation(async (_, { version, body }) => ({ ...page, version: version + 1, body }));
});
afterEach(async () => {
  await unmount(app);
  getSelection().removeAllRanges();
  document.body.replaceChildren();
  vi.clearAllMocks();
});
const settle = async (ms = 160) => {
  await new Promise((done) => setTimeout(done, ms));
  flushSync();
};
function start(props = {}) {
  document.body.innerHTML = '<h1 id="page-title" tabindex="-1"></h1><div class="markdown"><p>Restart the server. Then wait.</p></div><p id="other">Other words</p>';
  root = document.querySelector('.markdown');
  app = mount(TicketFromText, { target: document.body, props: { open, canEdit: true, element: () => root, ...props } });
  flushSync();
}
async function select(node, from, to) {
  getSelection().setBaseAndExtent(node, from, node, to);
  document.dispatchEvent(new Event('selectionchange'));
  await settle();
}
const button = (name) => [...document.querySelectorAll('button')].find((b) => (b.textContent.trim() || b.getAttribute('aria-label')) === name);
async function make(key = 'OPS-9') {
  await select(root.querySelector('p').firstChild, 0, 19);
  button('Create issue').click();
  flushSync();
  const request = issueUi.create;
  request.oncreated({ key });
  flushSync();
  return request;
}

it('offers an issue for selected text of the page, and only for that', async () => {
  start();
  expect(button('Create issue')).toBeUndefined();
  await select(document.getElementById('other').firstChild, 0, 5);
  expect(button('Create issue')).toBeUndefined();
  await select(root.querySelector('p').firstChild, 0, 7);
  expect(button('Create issue')).toBeDefined();
  expect(contextCommands().map((c) => c.id)).toContain('page-ticket');
  getSelection().removeAllRanges();
  document.dispatchEvent(new Event('selectionchange'));
  await settle();
  expect(button('Create issue')).toBeUndefined();
  expect(contextCommands().map((c) => c.id)).not.toContain('page-ticket');
});
it('not without a project that takes issues', async () => {
  projects.items = [projects.items[1]];
  start();
  await select(root.querySelector('p').firstChild, 0, 7);
  expect(button('Create issue')).toBeUndefined();
});
it('fills in the summary, and the text with a link back', async () => {
  start();
  const { summary, description, from } = await make();
  expect({ summary, description, from }).toEqual({
    summary: 'Restart the server.',
    description: '> Restart the server.\n\nFrom [In\\*stall](/p/x2345678)\n',
    from: { key: 'OPS', name: 'Operations' },
  });
});
it('says which place it is from, also a space, that takes no issues', async () => {
  open.adopt({ ...page, version: page.version + 1, project: { id: 's', key: null, name: 'ada' }, space: { name: 'ada' } });
  start();
  expect((await make()).from).toEqual({ key: null, name: 'ada’s personal project' });
});
it('changes nothing in the page unless you want it', async () => {
  start();
  await make();
  await settle();
  expect(document.activeElement.getAttribute('aria-label')).toBe('OPS-9 created. Add it to this page?');
  button('Leave the page as it is').click();
  flushSync();
  expect(document.querySelector('.offer')).toBeNull();
  expect(api.patch).not.toHaveBeenCalled();
});
it.each([
  ['may only read it', { canEdit: false }, () => {}],
  ['went to another page', {}, () => open.adopt({ ...page, id: 'y', short_id: 'y2345678' })],
])('does not offer to change the page when you %s', async (_, props, meanwhile) => {
  start(props);
  await select(root.querySelector('p').firstChild, 0, 19);
  button('Create issue').click();
  meanwhile();
  issueUi.create.oncreated({ key: 'OPS-9' });
  flushSync();
  expect(document.querySelector('.offer')).toBeNull();
});
it('stays at the text when the lines break elsewhere', async () => {
  start();
  await select(root.querySelector('p').firstChild, 0, 19);
  const top = () => (flushSync(), document.querySelector('.offer, .layer button, [style*="top"]')?.closest('[style*="top"]')?.getAttribute('style'));
  const before = top();
  Range.prototype.getClientRects = () => /** @type {any} */ ([new DOMRect(0, 100, 10, 10)]);
  window.dispatchEvent(new Event('resize'));
  expect(before).toBeTruthy();
  expect(top()).not.toBe(before);
});
it('adds the key after the selected text, and takes it out again', async () => {
  start();
  await make();
  button('Add').click();
  await settle(20);
  expect(api.patch).toHaveBeenLastCalledWith('/pages/x', { version: 3, body: 'Restart the server. OPS-9 Then wait.' });
  expect(open.page.version).toBe(4);
  expect(document.querySelector('.offer')).toBeNull();
  await toasts.items.at(-1).action.run();
  expect(api.patch).toHaveBeenLastCalledWith('/pages/x', { version: 4, body: page.body });
});
it('goes into the text of someone who saved meanwhile', async () => {
  start();
  await make();
  const { ApiError } = await vi.importActual('../lib/api.js');
  const theirs = { ...page, version: 7, body: 'New. Restart the server. Then wait.' };
  api.patch.mockRejectedValueOnce(Object.assign(new ApiError(409, {}), { status: 409, problem: { current: theirs } }));
  button('Add').click();
  await settle(20);
  expect(api.patch).toHaveBeenLastCalledWith('/pages/x', { version: 7, body: 'New. Restart the server. OPS-9 Then wait.' });
});
it.each([
  ['any other refusal', 422, 1],
  ['others who save all the time', 409, 4],
])('gives up on %s', async (_, status, times) => {
  start();
  await make();
  const { ApiError } = await vi.importActual('../lib/api.js');
  api.patch.mockRejectedValue(Object.assign(new ApiError(status, {}), { status, problem: { current: page } }));
  button('Add').click();
  await settle(20);
  expect(api.patch).toHaveBeenCalledTimes(times);
  expect(button('Add')).toBeDefined();
});
it('keeps the offer when it could not be saved', async () => {
  start();
  await make();
  api.patch.mockRejectedValueOnce(new Error('offline'));
  button('Add').click();
  await settle(20);
  expect(button('Add')).toBeDefined();
});
it('names all of them, when several were created', async () => {
  start();
  const { oncreated } = await make();
  oncreated({ key: 'OPS-10' });
  flushSync();
  button('Add').click();
  await settle(20);
  expect(api.patch.mock.calls[0][1].body).toBe('Restart the server. OPS-9 OPS-10 Then wait.');
});
it('offers nothing to those who only read, or are on another page by then', async () => {
  start({ canEdit: false });
  const { oncreated } = await make();
  expect(document.querySelector('.offer')).toBeNull();
  await unmount(app);
  start();
  open.adopt({ ...page, id: 'y' });
  oncreated({ key: 'OPS-11' });
  flushSync();
  expect(document.querySelector('.offer')).toBeNull();
});
